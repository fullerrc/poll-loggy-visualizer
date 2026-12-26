//! The real store against a real MongoDB, with documents shaped the way poll-loggy writes them.
//! Needs a Docker-compatible runtime, like poll-loggy's own integration test.

mod support;

use std::sync::Arc;

use axum::http::StatusCode;
use jiff::{SignedDuration, Timestamp};
use mongodb::bson::{self, Document, doc, oid::ObjectId};
use mongodb::{Client, Collection};
use poll_loggy_visualizer::domain::range::{TimeRange, Window};
use poll_loggy_visualizer::mongo::MongoReadingStore;
use poll_loggy_visualizer::store::ReadingStore;
use poll_loggy_visualizer::web::auth::AllowEveryone;
use poll_loggy_visualizer::web::router;
use support::{dashboard, get};
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage};

const COLLECTION: &str = "envDataRecord";

struct Database {
    /// Removed on drop.
    _container: ContainerAsync<GenericImage>,
    uri: String,
    readings: Collection<Document>,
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
        let readings = client.database("pollloggy").collection(COLLECTION);
        Self { _container: container, uri, readings }
    }

    async fn store(&self) -> MongoReadingStore {
        MongoReadingStore::connect(&self.uri, COLLECTION).await.unwrap()
    }

    async fn insert(&self, documents: Vec<Document>) {
        self.readings.insert_many(documents).await.unwrap();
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

#[tokio::test]
async fn reads_what_poll_loggy_writes() {
    let database = Database::start().await;
    let store = database.store().await;
    let now: Timestamp = "2026-12-20T12:00:30Z".parse().unwrap();
    let window = Window::ending_at(now, TimeRange::Day);

    // An empty database: the collection doesn't exist until poll-loggy's first save.
    assert_eq!(store.latest_at(now).await.unwrap(), None);
    assert!(store.history(window, SignedDuration::from_mins(5)).await.unwrap().buckets.is_empty());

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

    let latest = store.latest_at(now).await.unwrap().unwrap();
    assert_eq!(
        latest.recorded_at,
        now - SignedDuration::from_mins(1),
        "skips the implausible record"
    );
    assert_eq!(latest.temperature_c, 21.5);

    let history = store.history(window, SignedDuration::from_mins(5)).await.unwrap();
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
    assert_eq!((merged.pressure_hpa.min, merged.pressure_hpa.max), (1010.0, 1012.0));
    assert_eq!(history.rejected_readings, 1);
}

#[tokio::test]
async fn serves_stored_readings_over_http() {
    let database = Database::start().await;
    let now = Timestamp::now();
    let documents =
        (0..=240).map(|m| document(now - SignedDuration::from_mins(m), 22.4, 1013.2)).collect();
    database.insert(documents).await;
    let app = router(dashboard(Arc::new(database.store().await)), Arc::new(AllowEveryone));

    assert_eq!(get(&app, "/readyz").await.status, StatusCode::OK);

    let current = get(&app, "/api/v1/current").await.json();
    assert_eq!(current["current"]["stale"], false);
    assert_eq!(current["current"]["pressure_change"]["trend"], "steady");

    for range in ["24h", "7d", "30d", "90d", "1y"] {
        let overview = get(&app, &format!("/api/v1/overview?range={range}")).await.json();
        assert_eq!(overview["quality"]["readings"], 241, "{range}");
        assert_eq!(overview["quality"]["gaps"].as_array().unwrap().len(), 0, "{range}");
        assert!(overview["quality"]["coverage"].as_f64().unwrap() > 0.79, "{range}");
        assert_eq!(overview["comfort"][0]["share"], 1.0, "{range}");
    }
}

#[tokio::test]
async fn an_unreachable_database_is_reported_as_unavailable() {
    let uri = "mongodb://127.0.0.1:1/pollloggy?serverSelectionTimeoutMS=200";
    let store = MongoReadingStore::connect(uri, COLLECTION).await.unwrap();
    let app = router(dashboard(Arc::new(store)), Arc::new(AllowEveryone));

    assert_eq!(get(&app, "/healthz").await.status, StatusCode::OK);
    assert_eq!(get(&app, "/readyz").await.status, StatusCode::SERVICE_UNAVAILABLE);
}
