use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::dashboard::{CurrentConditions, Dashboard};
use crate::domain::analysis::Overview;
use crate::domain::insights::{Units, describe};
use crate::domain::range::TimeRange;
use crate::store::StoreError;

pub fn router(dashboard: Arc<Dashboard>) -> Router {
    Router::new()
        .route("/current", get(current))
        .route("/overview", get(overview))
        .with_state(dashboard)
}

pub struct ApiError(StoreError);

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        Self(error)
    }
}

impl IntoResponse for ApiError {
    /// Details go to the log only: driver errors can name internal hosts.
    fn into_response(self) -> Response {
        tracing::error!(error = %self.0, "request failed");
        let body = error_body("The readings database is unavailable.");
        (StatusCode::SERVICE_UNAVAILABLE, body).into_response()
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
}

fn error_body(error: &'static str) -> Json<ErrorBody> {
    Json(ErrorBody { error })
}

#[derive(Serialize)]
struct CurrentResponse {
    current: Option<CurrentConditions>,
}

async fn current(
    State(dashboard): State<Arc<Dashboard>>,
) -> Result<Json<CurrentResponse>, ApiError> {
    let current = dashboard.current_conditions(Timestamp::now()).await?;
    Ok(Json(CurrentResponse { current }))
}

#[derive(Deserialize)]
struct OverviewQuery {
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
    #[serde(flatten)]
    overview: Arc<Overview>,
}

async fn overview(
    State(dashboard): State<Arc<Dashboard>>,
    Query(query): Query<OverviewQuery>,
) -> Result<Json<OverviewResponse>, ApiError> {
    let overview = dashboard.overview(query.range, Timestamp::now()).await?;
    let insights = describe(&overview, query.units, &dashboard.settings().timezone);
    Ok(Json(OverviewResponse { insights, overview }))
}
