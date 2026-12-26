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
use poll_loggy_visualizer::store::{ReadingStore, StoreError};
use poll_loggy_visualizer::web::auth::{AccessPolicy, AllowEveryone, Principal};
use poll_loggy_visualizer::web::router;
use support::{dashboard, get};

#[derive(Default)]
struct FakeStore {
    readings: Vec<Reading>,
    broken: bool,
    history_calls: AtomicUsize,
}

impl FakeStore {
    fn with(readings: Vec<Reading>) -> Self {
        Self { readings, ..Self::default() }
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
    async fn latest_at(&self, instant: Timestamp) -> Result<Option<Reading>, StoreError> {
        self.check()?;
        let eligible = self.readings.iter().filter(|r| r.recorded_at <= instant);
        Ok(eligible.max_by_key(|r| r.recorded_at).copied())
    }

    async fn history(&self, window: Window, _step: SignedDuration) -> Result<History, StoreError> {
        self.check()?;
        self.history_calls.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        let steady = |value| Stat { avg: value, min: value, max: value };
        let buckets = self
            .readings
            .iter()
            .filter(|r| r.recorded_at >= window.previous_from)
            .map(|r| Bucket {
                start: r.recorded_at,
                first_reading_at: r.recorded_at,
                last_reading_at: r.recorded_at,
                readings: 1,
                temperature_c: steady(r.temperature_c),
                humidity: steady(r.humidity),
                pressure_hpa: steady(r.pressure_hpa),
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
        pressure_hpa,
    }
}

fn open_app(store: FakeStore) -> Router {
    router(dashboard(Arc::new(store)), Arc::new(AllowEveryone))
}

#[tokio::test]
async fn current_reports_conditions_and_pressure_trend() {
    let app = open_app(FakeStore::with(vec![
        reading(SignedDuration::from_hours(3) + SignedDuration::from_mins(1), 1015.0),
        reading(SignedDuration::from_secs(20), 1010.0),
    ]));

    let current = &get(&app, "/api/v1/current").await.json()["current"];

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

    let current = &get(&app, "/api/v1/current").await.json()["current"];

    assert_eq!(current["stale"], true);
    assert!(current["pressure_change"].is_null());
}

#[tokio::test]
async fn an_empty_database_is_not_an_error() {
    let app = open_app(FakeStore::default());

    assert!(get(&app, "/api/v1/current").await.json()["current"].is_null());
    let overview = get(&app, "/api/v1/overview").await;
    assert_eq!(overview.status, StatusCode::OK);
    assert!(overview.json()["summary"].is_null());
}

#[tokio::test]
async fn overview_words_insights_in_the_requested_units() {
    let app = open_app(FakeStore::with(vec![reading(SignedDuration::from_hours(1), 1010.0)]));

    let metric = get(&app, "/api/v1/overview?range=7d&units=metric").await.json();
    let imperial = get(&app, "/api/v1/overview?range=7d&units=imperial").await.json();

    assert_eq!(metric["range"], "7d");
    assert_eq!(metric["insights"][0], "The temperature averaged 20.0°C.");
    assert_eq!(imperial["insights"][0], "The temperature averaged 68.0°F.");
    assert_eq!(metric["series"], imperial["series"]);
}

#[tokio::test]
async fn unknown_parameters_are_client_errors() {
    let app = open_app(FakeStore::default());
    for query in ["range=100y", "units=kelvin"] {
        let reply = get(&app, &format!("/api/v1/overview?{query}")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{query}");
    }
}

#[tokio::test]
async fn concurrent_visitors_share_one_aggregation_per_range() {
    let store = Arc::new(FakeStore::default());
    let app = router(dashboard(store.clone()), Arc::new(AllowEveryone));

    tokio::join!(
        get(&app, "/api/v1/overview?range=30d"),
        get(&app, "/api/v1/overview?range=30d"),
        get(&app, "/api/v1/overview?range=30d"),
    );
    assert_eq!(store.history_calls.load(Ordering::SeqCst), 1);

    get(&app, "/api/v1/overview?range=7d").await;
    assert_eq!(store.history_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn database_failures_do_not_leak_details() {
    let app = open_app(FakeStore { broken: true, ..FakeStore::default() });
    for path in ["/api/v1/current", "/api/v1/overview", "/readyz"] {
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
    for path in ["/", "/app.js", "/api/v1/current", "/api/v1/overview", "/nope", "/api/v1/nope"] {
        assert_eq!(get(&app, path).await.status, StatusCode::UNAUTHORIZED, "{path}");
    }
    for path in ["/healthz", "/readyz"] {
        assert_eq!(get(&app, path).await.status, StatusCode::OK, "{path}");
    }
}
