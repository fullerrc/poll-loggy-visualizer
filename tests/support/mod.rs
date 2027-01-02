//! Helpers shared by the integration tests.
#![allow(dead_code)] // Each test binary uses its own subset.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use jiff::SignedDuration;
use poll_loggy_visualizer::dashboard::Dashboard;
use poll_loggy_visualizer::domain::analysis::AnalysisSettings;
use poll_loggy_visualizer::domain::climate::Limits;
use poll_loggy_visualizer::domain::sensor::{SensorCatalog, SensorId};
use poll_loggy_visualizer::store::ReadingStore;
use serde_json::Value;
use tower::ServiceExt;

/// The sensor poll-loggy started with.
pub const OFFICE: &str = "Office 01";
pub const BEDROOM: &str = "AA:BB:CC:DD:EE:FF:00:01";
pub const CRAWLSPACE: &str = "AA:BB:CC:DD:EE:FF:00:09";

pub fn dashboard(store: Arc<dyn ReadingStore>) -> Arc<Dashboard> {
    let settings = AnalysisSettings {
        timezone: jiff::tz::TimeZone::get("America/Chicago").unwrap(),
        limits: Limits::default(),
    };
    let catalog = SensorCatalog {
        original: SensorId::new(OFFICE),
        original_poll_interval: SignedDuration::from_mins(1),
        poll_interval: SignedDuration::from_mins(5),
        names: vec![(SensorId::new(BEDROOM), "Bedroom".to_owned())],
        crawlspace: vec![SensorId::new(CRAWLSPACE)],
    };
    Arc::new(Dashboard::new(store, catalog, settings))
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }
}

pub async fn get(app: &Router, path: &str) -> Reply {
    let request = Request::get(path).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}
