//! The HTTP surface over an in-memory store.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use axum::Router;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use jiff::{SignedDuration, Timestamp};
use poll_loggy_visualizer::domain::analysis::History;
use poll_loggy_visualizer::domain::bucket::{Bucket, Stat};
use poll_loggy_visualizer::domain::range::Window;
use poll_loggy_visualizer::domain::reading::Reading;
use poll_loggy_visualizer::domain::sensor::SensorId;
use poll_loggy_visualizer::store::{ReadingStore, StoreError};
use poll_loggy_visualizer::web::auth::{AccessPolicy, AllowEveryone, Principal};
use poll_loggy_visualizer::web::router;
use support::{BEDROOM, CRAWLSPACE, OFFICE, dashboard, get};

#[derive(Default)]
struct FakeStore {
    sensors: Vec<(SensorId, Vec<Reading>)>,
    broken: bool,
    history_calls: AtomicUsize,
}

impl FakeStore {
    /// A single sensor, the original one.
    fn with(readings: Vec<Reading>) -> Self {
        Self::with_sensors(vec![(OFFICE, readings)])
    }

    fn with_sensors(sensors: Vec<(&str, Vec<Reading>)>) -> Self {
        let sensors = sensors.into_iter().map(|(id, r)| (SensorId::new(id), r)).collect();
        Self { sensors, ..Self::default() }
    }

    fn readings_of(&self, sensor: &SensorId) -> impl Iterator<Item = &Reading> {
        self.sensors.iter().filter(move |(id, _)| id == sensor).flat_map(|(_, readings)| readings)
    }

    fn check(&self) -> Result<(), StoreError> {
        if self.broken {
            return Err(StoreError("connection refused by secret-host:27017".into()));
        }
        Ok(())
    }
}

#[async_trait]
impl ReadingStore for FakeStore {
    async fn sensor_ids(&self) -> Result<Vec<SensorId>, StoreError> {
        self.check()?;
        Ok(self.sensors.iter().map(|(id, _)| id.clone()).collect())
    }

    async fn latest_at(
        &self,
        sensor: &SensorId,
        instant: Timestamp,
    ) -> Result<Option<Reading>, StoreError> {
        self.check()?;
        let eligible = self.readings_of(sensor).filter(|r| r.recorded_at <= instant);
        Ok(eligible.max_by_key(|r| r.recorded_at).copied())
    }

    async fn history(
        &self,
        sensor: &SensorId,
        window: Window,
        _step: SignedDuration,
    ) -> Result<History, StoreError> {
        self.check()?;
        self.history_calls.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        let steady = |value| Stat { avg: value, min: value, max: value };
        let buckets = self
            .readings_of(sensor)
            .filter(|r| r.recorded_at >= window.previous_from)
            .map(|r| Bucket {
                start: r.recorded_at,
                first_reading_at: r.recorded_at,
                last_reading_at: r.recorded_at,
                readings: 1,
                temperature_c: steady(r.temperature_c),
                humidity: steady(r.humidity),
                pressure_hpa: r.pressure_hpa.map(steady),
            })
            .collect();
        Ok(History { buckets, rejected_readings: 0 })
    }

    async fn ping(&self) -> Result<(), StoreError> {
        self.check()
    }
}

fn reading(age: SignedDuration, pressure_hpa: f64) -> Reading {
    Reading {
        recorded_at: Timestamp::now() - age,
        temperature_c: 20.0,
        humidity: 50.0,
        pressure_hpa: Some(pressure_hpa),
    }
}

fn reading_without_pressure(age: SignedDuration, temperature_c: f64) -> Reading {
    Reading { temperature_c, pressure_hpa: None, ..reading(age, 0.0) }
}

const OFFICE_OVERVIEW: &str = "/api/v1/overview?sensor=Office+01";

fn open_app(store: FakeStore) -> Router {
    router(dashboard(Arc::new(store)), Arc::new(AllowEveryone))
}

#[tokio::test]
async fn current_reports_conditions_and_pressure_trend() {
    let app = open_app(FakeStore::with(vec![
        reading(SignedDuration::from_hours(3) + SignedDuration::from_mins(1), 1015.0),
        reading(SignedDuration::from_secs(20), 1010.0),
    ]));

    let current = &get(&app, "/api/v1/sensors").await.json()["sensors"][0]["current"];

    assert_eq!(current["temperature_c"], 20.0);
    assert_eq!(current["stale"], false);
    assert_eq!(current["pressure_change"]["hpa"], -5.0);
    assert_eq!(current["pressure_change"]["trend"], "falling_fast");
    assert!((current["dew_point_c"].as_f64().unwrap() - 9.3).abs() < 0.1);
}

#[tokio::test]
async fn old_readings_are_stale_and_have_no_trend_without_a_nearby_reference() {
    let app = open_app(FakeStore::with(vec![
        reading(SignedDuration::from_hours(9), 1015.0),
        reading(SignedDuration::from_hours(1), 1010.0),
    ]));

    let current = &get(&app, "/api/v1/sensors").await.json()["sensors"][0]["current"];

    assert_eq!(current["stale"], true);
    assert!(current["pressure_change"].is_null());
}

#[tokio::test]
async fn an_empty_database_is_not_an_error() {
    let app = open_app(FakeStore::default());

    for path in ["/api/v1/sensors", "/api/v1/comparison"] {
        let reply = get(&app, path).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(reply.json()["sensors"], serde_json::json!([]), "{path}");
    }
}

#[tokio::test]
async fn sensors_are_named_ordered_and_judged_by_their_own_schedule() {
    let age = SignedDuration::from_mins(8);
    let app = open_app(FakeStore::with_sensors(vec![
        (OFFICE, vec![reading(age, 1010.0)]),
        ("AA:BB:CC:DD:EE:FF:00:02", vec![]),
        (BEDROOM, vec![reading_without_pressure(age, 18.0)]),
    ]));

    let sensors = &get(&app, "/api/v1/sensors").await.json()["sensors"];

    let names: Vec<_> = (0..3).map(|i| sensors[i]["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Bedroom", "Office 01", "Sensor 00:02"]);
    assert_eq!(sensors[0]["current"]["stale"], false, "reports every five minutes");
    assert_eq!(sensors[1]["current"]["stale"], true, "reports every minute");
    assert!(sensors[2]["current"].is_null());
    assert_eq!(sensors[0]["current"]["condition"], "too_cold");
    assert!(sensors[0]["current"]["pressure_hpa"].is_null());
    assert!(sensors[0]["current"]["pressure_change"].is_null());
}

#[tokio::test]
async fn crawlspace_sensors_are_judged_by_damp_and_frost() {
    let damp =
        Reading { humidity: 72.0, ..reading_without_pressure(SignedDuration::from_mins(1), 15.0) };
    let app = open_app(FakeStore::with_sensors(vec![(CRAWLSPACE, vec![damp])]));

    let sensor = &get(&app, "/api/v1/sensors").await.json()["sensors"][0];
    assert_eq!(sensor["placement"], "crawlspace");
    assert_eq!(sensor["current"]["condition"], "damp");

    let path = format!("/api/v1/overview?sensor={CRAWLSPACE}");
    let overview = get(&app, &path).await.json();
    assert_eq!(overview["crawlspace_limits"]["max_humidity"], 60.0);
    assert_eq!(overview["conditions"][1], serde_json::json!({ "condition": "damp", "share": 1.0 }));
    let insights = overview["insights"].to_string();
    assert!(insights.contains("damp") && !insights.contains("comfort"), "{insights}");
}

#[tokio::test]
async fn comparison_covers_every_sensor() {
    let age = SignedDuration::from_hours(2);
    let app = open_app(FakeStore::with_sensors(vec![
        (OFFICE, vec![reading(age, 1010.0)]),
        (BEDROOM, vec![reading_without_pressure(age, 18.0)]),
    ]));

    let comparison = get(&app, "/api/v1/comparison?range=7d&units=metric").await.json();

    assert_eq!(
        comparison["insights"][0],
        "Office 01 was warmest, averaging 20.0°C. Bedroom was coolest at 18.0°C, a difference of 2.0°C."
    );
    let [bedroom, office] = [&comparison["sensors"][0], &comparison["sensors"][1]];
    assert_eq!(bedroom["id"], BEDROOM);
    assert!(bedroom["series"][0]["pressure_hpa"].is_null());
    assert!(bedroom["summary"]["pressure_hpa"].is_null());
    assert_eq!(office["summary"]["pressure_hpa"]["avg"], 1010.0);
}

#[tokio::test]
async fn overviews_exist_for_known_sensors_only() {
    let app = open_app(FakeStore::with(vec![reading(SignedDuration::from_hours(1), 1010.0)]));
    let status = |path: &'static str| {
        let app = app.clone();
        async move { get(&app, path).await.status }
    };
    assert_eq!(status(OFFICE_OVERVIEW).await, StatusCode::OK);
    assert_eq!(status("/api/v1/overview?sensor=nobody").await, StatusCode::NOT_FOUND);
    assert_eq!(status("/api/v1/overview").await, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn overview_words_insights_in_the_requested_units() {
    let app = open_app(FakeStore::with(vec![reading(SignedDuration::from_hours(1), 1010.0)]));

    let metric = get(&app, "/api/v1/overview?sensor=Office+01&range=7d&units=metric").await.json();
    let imperial =
        get(&app, "/api/v1/overview?sensor=Office+01&range=7d&units=imperial").await.json();

    assert_eq!(metric["range"], "7d");
    assert_eq!(metric["insights"][0], "The temperature averaged 20.0°C.");
    assert_eq!(imperial["insights"][0], "The temperature averaged 68.0°F.");
    assert_eq!(metric["series"], imperial["series"]);
}

#[tokio::test]
async fn unknown_parameters_are_client_errors() {
    let app = open_app(FakeStore::default());
    for query in ["range=100y", "units=kelvin"] {
        for path in [OFFICE_OVERVIEW, "/api/v1/comparison?"] {
            let reply = get(&app, &format!("{path}&{query}")).await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{path} {query}");
        }
    }
}

#[tokio::test]
async fn concurrent_visitors_share_one_aggregation_per_sensor_and_range() {
    let store = Arc::new(FakeStore::with_sensors(vec![(OFFICE, vec![]), (BEDROOM, vec![])]));
    let app = router(dashboard(store.clone()), Arc::new(AllowEveryone));

    tokio::join!(
        get(&app, "/api/v1/overview?sensor=Office+01&range=30d"),
        get(&app, "/api/v1/overview?sensor=Office+01&range=30d"),
        get(&app, "/api/v1/comparison?range=30d"),
    );
    assert_eq!(store.history_calls.load(Ordering::SeqCst), 2, "one per sensor");

    get(&app, "/api/v1/comparison?range=7d").await;
    assert_eq!(store.history_calls.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn database_failures_do_not_leak_details() {
    let app = open_app(FakeStore { broken: true, ..FakeStore::default() });
    for path in ["/api/v1/sensors", OFFICE_OVERVIEW, "/api/v1/comparison", "/readyz"] {
        let reply = get(&app, path).await;
        assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
        assert!(!reply.body.contains("secret-host"), "{}", reply.body);
    }
    assert_eq!(get(&app, "/healthz").await.status, StatusCode::OK);
}

#[tokio::test]
async fn serves_the_front_end_with_security_headers() {
    let app = open_app(FakeStore::default());
    for (path, content_type) in [
        ("/", "text/html"),
        ("/style.css", "text/css"),
        ("/app.js", "text/javascript"),
        ("/views.js", "text/javascript"),
        ("/charts.js", "text/javascript"),
        ("/format.js", "text/javascript"),
        ("/favicon.svg", "image/svg+xml"),
    ] {
        let reply = get(&app, path).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert!(reply.headers["content-type"].to_str().unwrap().starts_with(content_type));
        assert!(!reply.body.is_empty(), "{path} is empty");
        assert_eq!(reply.headers["x-frame-options"], "DENY");
        assert!(reply.headers.contains_key("content-security-policy"));
    }
    assert_eq!(get(&app, "/nope").await.status, StatusCode::NOT_FOUND);
}

struct DenyEveryone;

#[async_trait]
impl AccessPolicy for DenyEveryone {
    async fn authorize(&self, _request: &Parts) -> Result<Principal, Box<Response>> {
        Err(Box::new(StatusCode::UNAUTHORIZED.into_response()))
    }
}

/// Guards the seam a future OIDC policy relies on.
#[tokio::test]
async fn the_access_policy_guards_everything_but_the_probes() {
    let app = router(dashboard(Arc::new(FakeStore::default())), Arc::new(DenyEveryone));
    for path in ["/", "/app.js", "/api/v1/sensors", "/api/v1/comparison", "/nope", "/api/v1/nope"] {
        assert_eq!(get(&app, path).await.status, StatusCode::UNAUTHORIZED, "{path}");
    }
    for path in ["/healthz", "/readyz"] {
        assert_eq!(get(&app, path).await.status, StatusCode::OK, "{path}");
    }
}
