use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::dashboard::{Dashboard, SensorStatus};
use crate::domain::climate::CrawlspaceBounds;
use crate::domain::comparison::{SensorOverview, describe_comparison};
use crate::domain::insights::{Units, describe};
use crate::domain::range::TimeRange;
use crate::domain::sensor::SensorId;
use crate::store::StoreError;

pub fn router(dashboard: Arc<Dashboard>) -> Router {
    Router::new()
        .route("/sensors", get(sensors))
        .route("/comparison", get(comparison))
        .route("/overview", get(overview))
        .with_state(dashboard)
}

pub enum ApiError {
    Store(StoreError),
    UnknownSensor,
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl IntoResponse for ApiError {
    /// Details go to the log only: driver errors can name internal hosts.
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::Store(error) => {
                tracing::error!(%error, "request failed");
                (StatusCode::SERVICE_UNAVAILABLE, "The readings database is unavailable.")
            }
            Self::UnknownSensor => (StatusCode::NOT_FOUND, "There is no such sensor."),
        };
        (status, Json(ErrorBody { error: message })).into_response()
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
}

#[derive(Serialize)]
struct SensorsResponse {
    sensors: Vec<SensorStatus>,
}

async fn sensors(
    State(dashboard): State<Arc<Dashboard>>,
) -> Result<Json<SensorsResponse>, ApiError> {
    let sensors = dashboard.sensors(Timestamp::now()).await?;
    Ok(Json(SensorsResponse { sensors }))
}

#[derive(Deserialize)]
struct OverviewQuery {
    sensor: SensorId,
    #[serde(default = "default_range")]
    range: TimeRange,
    #[serde(default)]
    units: Units,
}

fn default_range() -> TimeRange {
    TimeRange::Day
}

#[derive(Serialize)]
struct OverviewResponse {
    /// Measurements stay in SI units. `units` only affects the wording here.
    insights: Vec<String>,
    /// What counts as damp or a freeze risk for sensors placed in a crawlspace.
    crawlspace_limits: CrawlspaceBounds,
    #[serde(flatten)]
    overview: SensorOverview,
}

async fn overview(
    State(dashboard): State<Arc<Dashboard>>,
    Query(query): Query<OverviewQuery>,
) -> Result<Json<OverviewResponse>, ApiError> {
    let overview = dashboard
        .overview(&query.sensor, query.range, Timestamp::now())
        .await?
        .ok_or(ApiError::UnknownSensor)?;
    let settings = dashboard.settings();
    let insights = describe(&overview, query.units, settings);
    let crawlspace_limits = settings.limits.crawlspace;
    Ok(Json(OverviewResponse { insights, crawlspace_limits, overview }))
}

#[derive(Deserialize)]
struct ComparisonQuery {
    #[serde(default = "default_range")]
    range: TimeRange,
    #[serde(default)]
    units: Units,
}

#[derive(Serialize)]
struct ComparisonResponse {
    insights: Vec<String>,
    sensors: Vec<SensorOverview>,
}

async fn comparison(
    State(dashboard): State<Arc<Dashboard>>,
    Query(query): Query<ComparisonQuery>,
) -> Result<Json<ComparisonResponse>, ApiError> {
    let sensors = dashboard.comparison(query.range, Timestamp::now()).await?;
    let insights = describe_comparison(&sensors, query.units, dashboard.settings());
    Ok(Json(ComparisonResponse { insights, sensors }))
}
