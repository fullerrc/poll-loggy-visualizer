//! The real store against a real MongoDB, with documents shaped the way poll-loggy writes them.
//! Needs a Docker-compatible runtime, like poll-loggy's own integration test.

mod support;

use std::sync::Arc;

use axum::http::StatusCode;
use jiff::{SignedDuration, Timestamp};
use mongodb::bson::{self, Document, doc, oid::ObjectId};
use mongodb::{Client, Collection};
use poll_loggy_visualizer::domain::analysis::History;
use poll_loggy_visualizer::domain::range::{TimeRange, Window};
use poll_loggy_visualizer::domain::sensor::SensorId;
use poll_loggy_visualizer::mongo::{Collections, MongoReadingStore};
use poll_loggy_visualizer::store::ReadingStore;
use poll_loggy_visualizer::web::auth::AllowEveryone;
use poll_loggy_visualizer::web::router;
use support::{BEDROOM, OFFICE, dashboard, get};
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage};

const ORIGINAL_COLLECTION: &str = "envDataRecord";
const COLLECTION: &str = "envDataRecordV2";

async fn connect(uri: &str) -> MongoReadingStore {
    let collections = Collections {
        readings: COLLECTION.to_owned(),
        original_readings: ORIGINAL_COLLECTION.to_owned(),
    };
    MongoReadingStore::connect(uri, &collections, office()).await.unwrap()
}

fn office() -> SensorId {
    SensorId::new(OFFICE)
}

struct Database {
    /// Removed on drop.
    _container: ContainerAsync<GenericImage>,
    uri: String,
    original: Collection<Document>,
    identified: Collection<Document>,
}

impl Database {
    async fn start() -> Self {
        let container = GenericImage::new("mongo", "8.0")
            .with_exposed_port(27017.tcp())
            .with_wait_for(WaitFor::message_on_stdout("Waiting for connections"))
            .start()
            .await
            .expect("MongoDB container starts; is Docker running and DOCKER_HOST set?");
        let port = container.get_host_port_ipv4(27017).await.unwrap();
        let uri = format!("mongodb://127.0.0.1:{port}/pollloggy");
        let client = Client::with_uri_str(&uri).await.unwrap();
        let database = client.database("pollloggy");
        Self {
            _container: container,
            uri,
            original: database.collection(ORIGINAL_COLLECTION),
            identified: database.collection(COLLECTION),
        }
    }

    async fn store(&self) -> MongoReadingStore {
        connect(&self.uri).await
    }

    async fn insert(&self, documents: Vec<Document>) {
        self.original.insert_many(documents).await.unwrap();
    }

    async fn insert_identified(&self, documents: Vec<Document>) {
        self.identified.insert_many(documents).await.unwrap();
    }
}

/// Mirrors a document captured from a running poll-loggy, float widening included.
fn document(at: Timestamp, temp_c: f32, pressure: f32) -> Document {
    let recorded = bson::DateTime::from_millis(at.as_millisecond());
    let unique = ObjectId::new().bytes();
    let id = ObjectId::from_parts(
        at.as_second() as u32,
        unique[4..9].try_into().unwrap(),
        unique[9..].try_into().unwrap(),
    );
    doc! {
        "_id": id,
        "temp_c": f64::from(temp_c),
        "temp_f": f64::from(temp_c * 1.8 + 32.0),
        "humidity": f64::from(41.2_f32),
        "pressure": f64::from(pressure),
        "createdAt": recorded,
        "updatedAt": recorded,
        "_class": "dev.robertfuller.pollloggy.models.EnvDataRecord",
    }
}

/// Mirrors a document captured from the collection with several sensors. Sensors without a
/// barometer get a pressure of zero.
fn identified_document(sensor: &str, at: Timestamp, temp_c: f32, pressure: f32) -> Document {
    let mut identified = document(at, temp_c, pressure);
    identified.insert("sensorIdentifier", sensor);
    identified.insert("_class", "dev.robertfuller.pollloggy.v2.models.EnvDataRecordV2");
    identified
}

#[tokio::test]
async fn reads_what_poll_loggy_writes() {
    let database = Database::start().await;
    let store = database.store().await;
    let now: Timestamp = "2026-12-20T12:00:30Z".parse().unwrap();
    let window = Window::ending_at(now, TimeRange::Day, STEP);

    // An empty database: the collection doesn't exist until poll-loggy's first save.
    assert!(store.sensor_ids().await.unwrap().is_empty());
    assert_eq!(store.latest_at(&office(), now).await.unwrap(), None);
    assert!(history(&store, OFFICE, window).await.buckets.is_empty());

    let zero_filled = doc! {
        "_id": ObjectId::from_parts(now.as_second() as u32, [9; 5], [9; 3]),
        "temp_c": 0.0, "temp_f": 0.0, "humidity": 0.0, "pressure": 0.0,
        "createdAt": bson::DateTime::from_millis(now.as_millisecond()),
    };
    database
        .insert(vec![
            document(window.previous_from - SignedDuration::from_mins(1), 50.0, 1000.0),
            document(window.previous_from, 15.0, 1001.0),
            document(window.from + SignedDuration::from_mins(1), 20.0, 1010.0),
            document(window.from + SignedDuration::from_mins(2), 22.0, 1012.0),
            document(now - SignedDuration::from_mins(1), 21.5, 1013.2),
            zero_filled,
            document(now + SignedDuration::from_mins(2), 60.0, 1000.0),
        ])
        .await;

    let latest = store.latest_at(&office(), now).await.unwrap().unwrap();
    assert_eq!(
        latest.recorded_at,
        now - SignedDuration::from_mins(1),
        "skips the implausible record"
    );
    assert_eq!(latest.temperature_c, 21.5);

    assert_eq!(store.sensor_ids().await.unwrap(), [office()]);
    let history = history(&store, OFFICE, window).await;
    let starts: Vec<_> = history.buckets.iter().map(|b| b.start).collect();
    assert_eq!(
        starts,
        [window.previous_from, window.from, now - SignedDuration::from_secs(5 * 60 + 30)],
        "only buckets inside the window, oldest first"
    );
    let merged = &history.buckets[1];
    assert_eq!(merged.readings, 2);
    assert_eq!(merged.first_reading_at, window.from + SignedDuration::from_mins(1));
    assert_eq!(merged.last_reading_at, window.from + SignedDuration::from_mins(2));
    assert_eq!(merged.temperature_c.avg, 21.0);
    let pressure = merged.pressure_hpa.unwrap();
    assert_eq!((pressure.min, pressure.max), (1010.0, 1012.0));
    assert_eq!(history.rejected_readings, 1);
}

const STEP: SignedDuration = SignedDuration::from_mins(5);

async fn history(store: &MongoReadingStore, sensor: &str, window: Window) -> History {
    store.history(&SensorId::new(sensor), window, STEP).await.unwrap()
}

#[tokio::test]
async fn tells_sensors_apart_and_accepts_missing_pressure() {
    let database = Database::start().await;
    let store = database.store().await;
    let now: Timestamp = "2026-12-20T12:00:00Z".parse().unwrap();
    let window = Window::ending_at(now, TimeRange::Day, STEP);
    let minutes_ago = |m| now - SignedDuration::from_mins(m);
    let other = "AA:BB:CC:DD:EE:FF:00:02";
    database.insert(vec![document(minutes_ago(1), 24.0, 1000.0)]).await;
    database
        .insert_identified(vec![
            identified_document(BEDROOM, minutes_ago(10), 18.0, 0.0),
            identified_document(BEDROOM, minutes_ago(5), 18.5, 0.0),
            identified_document(BEDROOM, minutes_ago(4), 18.5, 50.0),
            identified_document(other, minutes_ago(3), 20.0, 0.0),
        ])
        .await;

    let mut ids = store.sensor_ids().await.unwrap();
    ids.sort();
    assert_eq!(ids, [BEDROOM, other, OFFICE].map(SensorId::new));

    let latest = store.latest_at(&SensorId::new(BEDROOM), now).await.unwrap().unwrap();
    assert_eq!((latest.temperature_c, latest.pressure_hpa), (18.5, None));
    assert_eq!(latest.recorded_at, minutes_ago(5), "50 hPa is a fault, zero means no barometer");

    let bedroom = history(&store, BEDROOM, window).await;
    assert_eq!(bedroom.buckets.iter().map(|b| b.readings).collect::<Vec<_>>(), [1, 1]);
    assert!(bedroom.buckets.iter().all(|b| b.pressure_hpa.is_none()));
    assert_eq!(bedroom.rejected_readings, 1);
}

/// poll-loggy plans to store the original sensor alongside the others.
#[tokio::test]
async fn the_original_sensor_keeps_its_history_when_it_moves() {
    let database = Database::start().await;
    let store = database.store().await;
    let now: Timestamp = "2026-12-20T12:00:00Z".parse().unwrap();
    let window = Window::ending_at(now, TimeRange::Day, STEP);
    let minutes_ago = |m| now - SignedDuration::from_mins(m);
    database.insert((6..=20).map(|m| document(minutes_ago(m), 20.0, 1000.0)).collect()).await;
    // Overlaps by five minutes, as if both were written for a while.
    let moved = (1..=10).map(|m| identified_document(OFFICE, minutes_ago(m), 22.0, 1001.0));
    database.insert_identified(moved.collect()).await;

    assert_eq!(store.sensor_ids().await.unwrap(), [office()], "still a single sensor");
    let latest = store.latest_at(&office(), now).await.unwrap().unwrap();
    assert_eq!(latest.temperature_c, 22.0);
    let earlier = store.latest_at(&office(), minutes_ago(15)).await.unwrap().unwrap();
    assert_eq!(earlier.temperature_c, 20.0);

    let buckets = history(&store, OFFICE, window).await.buckets;
    assert_eq!(buckets.iter().map(|b| b.readings).sum::<u64>(), 20, "nothing counted twice");
    assert_eq!(buckets.first().unwrap().temperature_c.avg, 20.0);
    assert_eq!(buckets.last().unwrap().temperature_c.avg, 22.0);
}

#[tokio::test]
async fn serves_stored_readings_over_http() {
    let database = Database::start().await;
    let now = Timestamp::now();
    let documents =
        (0..=240).map(|m| document(now - SignedDuration::from_mins(m), 22.4, 1013.2)).collect();
    database.insert(documents).await;
    let bedroom = (0..=48)
        .map(|n| identified_document(BEDROOM, now - SignedDuration::from_mins(5 * n), 21.0, 0.0));
    database.insert_identified(bedroom.collect()).await;
    let app = router(dashboard(Arc::new(database.store().await)), Arc::new(AllowEveryone));

    assert_eq!(get(&app, "/readyz").await.status, StatusCode::OK);

    let sensors = &get(&app, "/api/v1/sensors").await.json()["sensors"];
    assert_eq!(sensors[0]["current"]["stale"], false);
    assert_eq!(sensors[1]["current"]["stale"], false);
    assert_eq!(sensors[1]["current"]["pressure_change"]["trend"], "steady");

    for range in ["24h", "7d", "30d", "90d", "1y"] {
        let comparison = get(&app, &format!("/api/v1/comparison?range={range}")).await.json();
        for (index, readings) in [(0, 49), (1, 241)] {
            let overview = &comparison["sensors"][index];
            assert_eq!(overview["quality"]["readings"], readings, "{range}");
            assert_eq!(overview["quality"]["gaps"].as_array().unwrap().len(), 0, "{range}");
            assert!(overview["quality"]["coverage"].as_f64().unwrap() > 0.79, "{range}");
            assert_eq!(overview["conditions"][0]["share"], 1.0, "{range}");
        }
    }
}

#[tokio::test]
async fn an_unreachable_database_is_reported_as_unavailable() {
    let uri = "mongodb://127.0.0.1:1/pollloggy?serverSelectionTimeoutMS=200";
    let store = connect(uri).await;
    let app = router(dashboard(Arc::new(store)), Arc::new(AllowEveryone));

    assert_eq!(get(&app, "/healthz").await.status, StatusCode::OK);
    assert_eq!(get(&app, "/readyz").await.status, StatusCode::SERVICE_UNAVAILABLE);
}
