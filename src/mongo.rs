//! Reads the collection poll-loggy writes through Spring Data MongoDB.

use std::time::Duration as StdDuration;

use async_trait::async_trait;
use futures_util::TryStreamExt;
use jiff::{SignedDuration, Timestamp};
use mongodb::bson::{self, Bson, Document, doc, oid::ObjectId};
use mongodb::options::ClientOptions;
use mongodb::{Client, Collection, Database};
use serde::Deserialize;

use crate::domain::analysis::History;
use crate::domain::bucket::{Bucket, Stat};
use crate::domain::range::Window;
use crate::domain::reading::{
    PLAUSIBLE_HUMIDITY, PLAUSIBLE_PRESSURE_HPA, PLAUSIBLE_TEMPERATURE_C, Reading,
};
use crate::store::{ReadingStore, StoreError};

/// Spring Data's default when the connection string names no database.
const DEFAULT_DATABASE: &str = "test";
const SERVER_SELECTION_TIMEOUT: StdDuration = StdDuration::from_secs(5);
const LOOKUP_TIME_LIMIT: StdDuration = StdDuration::from_secs(5);
const AGGREGATION_TIME_LIMIT: StdDuration = StdDuration::from_secs(25);

/// How far a document's `_id` timestamp may drift from its `createdAt`. Both come from the same
/// poll-loggy process moments apart, so this is generous.
const ID_CLOCK_SLACK: SignedDuration = SignedDuration::from_mins(5);

pub struct MongoReadingStore {
    database: Database,
    collection: Collection<Document>,
}

#[derive(Deserialize)]
struct ReadingDocument {
    temp_c: f64,
    humidity: f64,
    pressure: f64,
    #[serde(rename = "createdAt")]
    created_at: bson::DateTime,
}

#[derive(Deserialize)]
struct BucketDocument {
    #[serde(rename = "_id")]
    start: bson::DateTime,
    first_reading_at: Option<bson::DateTime>,
    last_reading_at: Option<bson::DateTime>,
    readings: i64,
    rejected: i64,
    temp_c: StatDocument,
    humidity: StatDocument,
    pressure: StatDocument,
}

/// All `None` when every reading in the bucket was implausible.
#[derive(Deserialize)]
struct StatDocument {
    avg: Option<f64>,
    min: Option<f64>,
    max: Option<f64>,
}

impl MongoReadingStore {
    /// Prepares the client. Connections open lazily, so this succeeds while MongoDB is down.
    pub async fn connect(uri: &str, collection: &str) -> Result<Self, StoreError> {
        let mut options = ClientOptions::parse(uri).await?;
        options.app_name.get_or_insert_with(|| env!("CARGO_PKG_NAME").to_owned());
        options.server_selection_timeout.get_or_insert(SERVER_SELECTION_TIMEOUT);
        let client = Client::with_options(options)?;
        let database =
            client.default_database().unwrap_or_else(|| client.database(DEFAULT_DATABASE));
        let collection = database.collection(collection);
        Ok(Self { database, collection })
    }
}

#[async_trait]
impl ReadingStore for MongoReadingStore {
    async fn latest_at(&self, instant: Timestamp) -> Result<Option<Reading>, StoreError> {
        let mut filter = plausible_filter();
        filter.insert("_id", doc! { "$lte": first_id_at(instant + ID_CLOCK_SLACK) });
        filter.insert("createdAt", doc! { "$lte": to_bson(instant) });
        let found = self
            .collection
            .clone_with_type::<ReadingDocument>()
            .find_one(filter)
            .sort(doc! { "_id": -1 })
            .max_time(LOOKUP_TIME_LIMIT)
            .await?;
        Ok(found.map(Reading::from))
    }

    async fn history(&self, window: Window, step: SignedDuration) -> Result<History, StoreError> {
        let mut rows = self
            .collection
            .aggregate(history_pipeline(window, step))
            .max_time(AGGREGATION_TIME_LIMIT)
            .with_type::<BucketDocument>()
            .await?;
        let mut history = History::default();
        while let Some(row) = rows.try_next().await? {
            if row.start.timestamp_millis() >= window.from.as_millisecond() {
                history.rejected_readings += row.rejected.unsigned_abs();
            }
            history.buckets.extend(row.into_bucket());
        }
        Ok(history)
    }

    async fn ping(&self) -> Result<(), StoreError> {
        self.database.run_command(doc! { "ping": 1 }).await?;
        Ok(())
    }
}

/// poll-loggy doesn't index `createdAt`, and this service has no business writing indexes. The
/// always-indexed `_id` embeds its creation time, so it narrows the scan and `createdAt` decides.
fn history_pipeline(window: Window, step: SignedDuration) -> Vec<Document> {
    vec![
        doc! { "$match": {
            "_id": {
                "$gte": first_id_at(window.previous_from - ID_CLOCK_SLACK),
                "$lte": first_id_at(window.to + ID_CLOCK_SLACK),
            },
            "createdAt": { "$gte": to_bson(window.previous_from), "$lte": to_bson(window.to) },
        }},
        doc! { "$set": { "plausible": plausible_expression() } },
        doc! { "$group": {
            "_id": { "$dateTrunc": {
                "date": "$createdAt", "unit": "minute", "binSize": step.as_mins(),
            }},
            "first_reading_at": { "$min": when_plausible("$createdAt") },
            "last_reading_at": { "$max": when_plausible("$createdAt") },
            "readings": { "$sum": { "$cond": ["$plausible", 1_i64, 0_i64] } },
            "rejected": { "$sum": { "$cond": ["$plausible", 0_i64, 1_i64] } },
            "temp_c_avg": { "$avg": when_plausible("$temp_c") },
            "temp_c_min": { "$min": when_plausible("$temp_c") },
            "temp_c_max": { "$max": when_plausible("$temp_c") },
            "humidity_avg": { "$avg": when_plausible("$humidity") },
            "humidity_min": { "$min": when_plausible("$humidity") },
            "humidity_max": { "$max": when_plausible("$humidity") },
            "pressure_avg": { "$avg": when_plausible("$pressure") },
            "pressure_min": { "$min": when_plausible("$pressure") },
            "pressure_max": { "$max": when_plausible("$pressure") },
        }},
        doc! { "$sort": { "_id": 1 } },
        doc! { "$project": {
            "first_reading_at": 1,
            "last_reading_at": 1,
            "readings": 1,
            "rejected": 1,
            "temp_c": { "avg": "$temp_c_avg", "min": "$temp_c_min", "max": "$temp_c_max" },
            "humidity": { "avg": "$humidity_avg", "min": "$humidity_min", "max": "$humidity_max" },
            "pressure": { "avg": "$pressure_avg", "min": "$pressure_min", "max": "$pressure_max" },
        }},
    ]
}

/// The sensor fields and their plausible limits, by the names poll-loggy stores them under.
const PLAUSIBLE_FIELDS: [(&str, (f64, f64)); 3] = [
    ("temp_c", PLAUSIBLE_TEMPERATURE_C),
    ("humidity", PLAUSIBLE_HUMIDITY),
    ("pressure", PLAUSIBLE_PRESSURE_HPA),
];

fn plausible_filter() -> Document {
    PLAUSIBLE_FIELDS
        .into_iter()
        .map(|(field, (low, high))| (field.to_owned(), doc! { "$gte": low, "$lte": high }.into()))
        .collect()
}

fn plausible_expression() -> Document {
    let conditions: Vec<Bson> = PLAUSIBLE_FIELDS
        .into_iter()
        .flat_map(|(field, (low, high))| {
            let path = format!("${field}");
            [Bson::from(doc! { "$gte": [&path, low] }), Bson::from(doc! { "$lte": [&path, high] })]
        })
        .collect();
    doc! { "$and": conditions }
}

/// `$avg`, `$min` and `$max` all skip nulls.
fn when_plausible(field: &str) -> Document {
    doc! { "$cond": ["$plausible", field, Bson::Null] }
}

/// The smallest ObjectId that could have been generated at `instant`.
pub fn first_id_at(instant: Timestamp) -> ObjectId {
    let seconds = u32::try_from(instant.as_second().max(0)).unwrap_or(u32::MAX);
    ObjectId::from_parts(seconds, [0; 5], [0; 3])
}

fn to_bson(instant: Timestamp) -> bson::DateTime {
    bson::DateTime::from_millis(instant.as_millisecond())
}

fn from_bson(instant: bson::DateTime) -> Timestamp {
    Timestamp::from_millisecond(instant.timestamp_millis()).unwrap_or_default()
}

impl From<ReadingDocument> for Reading {
    fn from(document: ReadingDocument) -> Self {
        Self {
            recorded_at: from_bson(document.created_at),
            temperature_c: document.temp_c,
            humidity: document.humidity,
            pressure_hpa: document.pressure,
        }
    }
}

impl BucketDocument {
    fn into_bucket(self) -> Option<Bucket> {
        Some(Bucket {
            start: from_bson(self.start),
            first_reading_at: from_bson(self.first_reading_at?),
            last_reading_at: from_bson(self.last_reading_at?),
            readings: u64::try_from(self.readings).ok().filter(|&n| n > 0)?,
            temperature_c: self.temp_c.into_stat()?,
            humidity: self.humidity.into_stat()?,
            pressure_hpa: self.pressure.into_stat()?,
        })
    }
}

impl StatDocument {
    fn into_stat(self) -> Option<Stat> {
        Some(Stat { avg: self.avg?, min: self.min?, max: self.max? })
    }
}

impl From<mongodb::error::Error> for StoreError {
    fn from(error: mongodb::error::Error) -> Self {
        Self(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_id_embeds_the_instant() {
        let instant: Timestamp = "2026-12-01T00:00:00Z".parse().unwrap();
        assert_eq!(from_bson(first_id_at(instant).timestamp()), instant);
    }

    #[test]
    fn first_id_clamps_instants_an_object_id_cannot_hold() {
        assert_eq!(first_id_at(Timestamp::MIN), ObjectId::from_bytes([0; 12]));
    }

    #[test]
    fn buckets_without_plausible_readings_are_dropped() {
        let nothing = || StatDocument { avg: None, min: None, max: None };
        let document = BucketDocument {
            start: bson::DateTime::from_millis(0),
            first_reading_at: None,
            last_reading_at: None,
            readings: 0,
            rejected: 5,
            temp_c: nothing(),
            humidity: nothing(),
            pressure: nothing(),
        };
        assert_eq!(document.into_bucket(), None);
    }
}
