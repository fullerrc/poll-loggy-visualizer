//! Reads the collections poll-loggy writes through Spring Data MongoDB.
//!
//! `envDataRecordV2` holds every sensor, told apart by `sensorIdentifier`. The older
//! `envDataRecord` holds one sensor and no identifier; its readings belong to that sensor's
//! history wherever the sensor is stored from now on.

use std::collections::BTreeMap;
use std::time::Duration as StdDuration;

use async_trait::async_trait;
use futures_util::TryStreamExt;
use futures_util::future::try_join_all;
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
use crate::domain::sensor::SensorId;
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
    readings: Collection<Document>,
    original: OriginalSensor,
}

/// The sensor whose readings predate sensor identifiers.
struct OriginalSensor {
    id: SensorId,
    readings: Collection<Document>,
}

#[derive(Debug, Clone)]
pub struct Collections {
    /// Readings that carry a sensor identifier.
    pub readings: String,
    /// Readings of the original sensor, from before there were identifiers.
    pub original_readings: String,
}

/// A collection together with the filter that selects one sensor in it.
struct Source<'a> {
    collection: &'a Collection<Document>,
    selector: Document,
}

#[derive(Deserialize)]
struct ReadingDocument {
    temp_c: f64,
    humidity: f64,
    pressure: Option<f64>,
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

/// All `None` when no reading in the bucket had a usable value.
#[derive(Deserialize)]
struct StatDocument {
    avg: Option<f64>,
    min: Option<f64>,
    max: Option<f64>,
}

impl MongoReadingStore {
    /// Prepares the client. Connections open lazily, so this succeeds while MongoDB is down.
    pub async fn connect(
        uri: &str,
        collections: &Collections,
        original_sensor: SensorId,
    ) -> Result<Self, StoreError> {
        let mut options = ClientOptions::parse(uri).await?;
        options.app_name.get_or_insert_with(|| env!("CARGO_PKG_NAME").to_owned());
        options.server_selection_timeout.get_or_insert(SERVER_SELECTION_TIMEOUT);
        let client = Client::with_options(options)?;
        let database =
            client.default_database().unwrap_or_else(|| client.database(DEFAULT_DATABASE));
        let readings = database.collection(&collections.readings);
        let original = OriginalSensor {
            id: original_sensor,
            readings: database.collection(&collections.original_readings),
        };
        Ok(Self { database, readings, original })
    }

    fn sources(&self, sensor: &SensorId) -> Vec<Source<'_>> {
        let identified = Source {
            collection: &self.readings,
            selector: doc! { "sensorIdentifier": sensor.as_str() },
        };
        let unidentified = (*sensor == self.original.id)
            .then(|| Source { collection: &self.original.readings, selector: Document::new() });
        [identified].into_iter().chain(unidentified).collect()
    }
}

#[async_trait]
impl ReadingStore for MongoReadingStore {
    async fn sensor_ids(&self) -> Result<Vec<SensorId>, StoreError> {
        let values =
            self.readings.distinct("sensorIdentifier", doc! {}).max_time(LOOKUP_TIME_LIMIT).await?;
        let mut ids: Vec<SensorId> = values
            .into_iter()
            .filter_map(|value| value.as_str().filter(|id| !id.is_empty()).map(SensorId::new))
            .collect();
        if !ids.contains(&self.original.id)
            && self.original.readings.find_one(doc! {}).max_time(LOOKUP_TIME_LIMIT).await?.is_some()
        {
            ids.push(self.original.id.clone());
        }
        Ok(ids)
    }

    async fn latest_at(
        &self,
        sensor: &SensorId,
        instant: Timestamp,
    ) -> Result<Option<Reading>, StoreError> {
        let sources = self.sources(sensor);
        let candidates = try_join_all(sources.iter().map(|s| s.latest_at(instant))).await?;
        Ok(candidates.into_iter().flatten().max_by_key(|reading| reading.recorded_at))
    }

    async fn history(
        &self,
        sensor: &SensorId,
        window: Window,
        step: SignedDuration,
    ) -> Result<History, StoreError> {
        let sources = self.sources(sensor);
        let rows = try_join_all(sources.iter().map(|s| s.buckets(window, step))).await?;
        Ok(merge(rows.into_iter().flatten(), window))
    }

    async fn ping(&self) -> Result<(), StoreError> {
        self.database.run_command(doc! { "ping": 1 }).await?;
        Ok(())
    }
}

impl Source<'_> {
    async fn latest_at(&self, instant: Timestamp) -> Result<Option<Reading>, StoreError> {
        let mut filter = self.selector.clone();
        filter.extend(plausible_filter());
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

    async fn buckets(
        &self,
        window: Window,
        step: SignedDuration,
    ) -> Result<Vec<BucketDocument>, StoreError> {
        let rows = self
            .collection
            .aggregate(history_pipeline(&self.selector, window, step))
            .max_time(AGGREGATION_TIME_LIMIT)
            .with_type::<BucketDocument>()
            .await?;
        Ok(rows.try_collect().await?)
    }
}

/// Where both collections cover the same slice of time, the fuller one counts and the other is
/// ignored. That way readings stored twice, or copied over later, are never counted twice.
fn merge(rows: impl Iterator<Item = BucketDocument>, window: Window) -> History {
    let mut fullest: BTreeMap<bson::DateTime, BucketDocument> = BTreeMap::new();
    for row in rows {
        match fullest.get(&row.start) {
            Some(other) if other.readings >= row.readings => {}
            _ => {
                fullest.insert(row.start, row);
            }
        }
    }
    let mut history = History::default();
    for row in fullest.into_values() {
        if row.start.timestamp_millis() >= window.from.as_millisecond() {
            history.rejected_readings += row.rejected.unsigned_abs();
        }
        history.buckets.extend(row.into_bucket());
    }
    history
}

/// poll-loggy doesn't index `createdAt`, and this service has no business writing indexes. The
/// always-indexed `_id` embeds its creation time, so it narrows the scan and `createdAt` decides.
fn history_pipeline(selector: &Document, window: Window, step: SignedDuration) -> Vec<Document> {
    let mut filter = selector.clone();
    filter.extend(doc! {
        "_id": {
            "$gte": first_id_at(window.previous_from - ID_CLOCK_SLACK),
            "$lte": first_id_at(window.to + ID_CLOCK_SLACK),
        },
        "createdAt": { "$gte": to_bson(window.previous_from), "$lte": to_bson(window.to) },
    });
    vec![
        doc! { "$match": filter },
        doc! { "$set": { "pressure": pressure_or_null() } },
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

/// The fields every sensor has and their plausible limits, by the names poll-loggy uses.
const REQUIRED_FIELDS: [(&str, (f64, f64)); 2] =
    [("temp_c", PLAUSIBLE_TEMPERATURE_C), ("humidity", PLAUSIBLE_HUMIDITY)];

/// poll-loggy stores this for sensors that don't measure pressure.
const NO_PRESSURE: f64 = 0.0;

fn plausible_filter() -> Document {
    let (low, high) = PLAUSIBLE_PRESSURE_HPA;
    let mut filter: Document = REQUIRED_FIELDS
        .into_iter()
        .map(|(field, (low, high))| (field.to_owned(), doc! { "$gte": low, "$lte": high }.into()))
        .collect();
    filter.insert(
        "$or",
        [
            doc! { "pressure": { "$in": [NO_PRESSURE, Bson::Null] } },
            doc! { "pressure": { "$gte": low, "$lte": high } },
        ]
        .to_vec(),
    );
    filter
}

/// The same rule as `plausible_filter`, for use after `pressure_or_null`.
fn plausible_expression() -> Document {
    let mut conditions: Vec<Document> = REQUIRED_FIELDS
        .into_iter()
        .map(|(field, limits)| within(&format!("${field}"), limits))
        .collect();
    conditions.push(doc! { "$or": [
        { "$eq": ["$pressure", Bson::Null] },
        within("$pressure", PLAUSIBLE_PRESSURE_HPA),
    ]});
    doc! { "$and": conditions }
}

fn within(path: &str, (low, high): (f64, f64)) -> Document {
    doc! { "$and": [{ "$gte": [path, low] }, { "$lte": [path, high] }] }
}

fn pressure_or_null() -> Document {
    let pressure = doc! { "$ifNull": ["$pressure", NO_PRESSURE] };
    doc! { "$cond": [{ "$eq": [pressure, NO_PRESSURE] }, Bson::Null, "$pressure"] }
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
            pressure_hpa: document.pressure.filter(|&p| p != NO_PRESSURE),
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
            pressure_hpa: self.pressure.into_stat(),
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
        let document = BucketDocument { readings: 0, rejected: 5, ..row(0, 20.0) };
        assert_eq!(document.into_bucket(), None);
    }

    #[test]
    fn overlapping_collections_are_not_counted_twice() {
        let window = Window {
            previous_from: Timestamp::UNIX_EPOCH,
            from: Timestamp::UNIX_EPOCH,
            to: Timestamp::UNIX_EPOCH + SignedDuration::from_hours(3),
        };
        let partial = BucketDocument { readings: 10, rejected: 1, ..row(1, 99.0) };
        let identified = vec![partial, row(2, 22.0)];
        let original = vec![row(0, 20.0), row(1, 21.0)];

        let history = merge(identified.into_iter().chain(original), window);

        let temperatures: Vec<_> = history.buckets.iter().map(|b| b.temperature_c.avg).collect();
        assert_eq!(temperatures, [20.0, 21.0, 22.0], "chronological, the fuller bucket wins");
        assert_eq!(history.rejected_readings, 0);
    }

    fn row(hour: i64, temperature_c: f64) -> BucketDocument {
        let start = bson::DateTime::from_millis(hour * 3_600_000);
        let steady = |value| StatDocument { avg: Some(value), min: Some(value), max: Some(value) };
        BucketDocument {
            start,
            first_reading_at: Some(start),
            last_reading_at: Some(start),
            readings: 60,
            rejected: 0,
            temp_c: steady(temperature_c),
            humidity: steady(45.0),
            pressure: StatDocument { avg: None, min: None, max: None },
        }
    }
}
