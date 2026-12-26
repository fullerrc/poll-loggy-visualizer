//! The use cases behind the web API.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use tokio::sync::Mutex;

use crate::domain::analysis::{AnalysisSettings, Overview, analyze};
use crate::domain::climate::{PressureTrend, dew_point_c};
use crate::domain::range::{TimeRange, Window};
use crate::domain::reading::Reading;
use crate::store::{ReadingStore, StoreError};

const TREND_INTERVAL: SignedDuration = SignedDuration::from_hours(3);
/// How much older than three hours the comparison reading may be.
const TREND_TOLERANCE: SignedDuration = SignedDuration::from_mins(30);
const MINIMUM_STALENESS: SignedDuration = SignedDuration::from_mins(3);

#[derive(Debug, Serialize)]
pub struct CurrentConditions {
    pub recorded_at: Timestamp,
    pub temperature_c: f64,
    pub humidity: f64,
    pub pressure_hpa: f64,
    pub dew_point_c: f64,
    /// Several polls have been missed, so this no longer describes the present.
    pub stale: bool,
    pub pressure_change: Option<PressureChange>,
}

#[derive(Debug, Serialize)]
pub struct PressureChange {
    pub hpa: f64,
    pub trend: PressureTrend,
}

pub struct Dashboard {
    store: Arc<dyn ReadingStore>,
    settings: AnalysisSettings,
    /// One lock per range: concurrent visitors wait for a single aggregation instead of each
    /// starting their own.
    overviews: HashMap<TimeRange, Mutex<Option<CachedOverview>>>,
}

struct CachedOverview {
    computed_at: Instant,
    overview: Arc<Overview>,
}

impl Dashboard {
    pub fn new(store: Arc<dyn ReadingStore>, settings: AnalysisSettings) -> Self {
        let overviews = TimeRange::ALL.into_iter().map(|r| (r, Mutex::new(None))).collect();
        Self { store, settings, overviews }
    }

    pub fn settings(&self) -> &AnalysisSettings {
        &self.settings
    }

    pub async fn check_store(&self) -> Result<(), StoreError> {
        self.store.ping().await
    }

    /// `None` until poll-loggy has stored its first plausible reading.
    pub async fn current_conditions(
        &self,
        now: Timestamp,
    ) -> Result<Option<CurrentConditions>, StoreError> {
        let Some(latest) = self.store.latest_at(now).await? else {
            return Ok(None);
        };
        let reference_time = latest.recorded_at - TREND_INTERVAL;
        let earlier = self.store.latest_at(reference_time).await?.filter(|reading| {
            reference_time.duration_since(reading.recorded_at) <= TREND_TOLERANCE
        });
        let stale_after = (self.settings.poll_interval * 3).max(MINIMUM_STALENESS);
        Ok(Some(CurrentConditions {
            recorded_at: latest.recorded_at,
            temperature_c: latest.temperature_c,
            humidity: latest.humidity,
            pressure_hpa: latest.pressure_hpa,
            dew_point_c: dew_point_c(latest.temperature_c, latest.humidity),
            stale: now.duration_since(latest.recorded_at) > stale_after,
            pressure_change: earlier.map(|reading| PressureChange::between(&reading, &latest)),
        }))
    }

    pub async fn overview(
        &self,
        range: TimeRange,
        now: Timestamp,
    ) -> Result<Arc<Overview>, StoreError> {
        let mut cached = self.overviews[&range].lock().await;
        if let Some(entry) = &*cached
            && entry.computed_at.elapsed() < cache_lifetime(range)
        {
            return Ok(entry.overview.clone());
        }
        let window = Window::ending_at(now, range);
        let history = self.store.history(window, range.analysis_step()).await?;
        let overview = Arc::new(analyze(&history, range, window, &self.settings));
        *cached = Some(CachedOverview { computed_at: Instant::now(), overview: overview.clone() });
        Ok(overview)
    }
}

impl PressureChange {
    fn between(earlier: &Reading, later: &Reading) -> Self {
        let hpa = later.pressure_hpa - earlier.pressure_hpa;
        Self { hpa, trend: PressureTrend::from_three_hour_change(hpa) }
    }
}

/// Long ranges cost more to compute and change less from one minute to the next.
fn cache_lifetime(range: TimeRange) -> std::time::Duration {
    std::time::Duration::from_secs(match range {
        TimeRange::Day | TimeRange::Week => 60,
        TimeRange::Month | TimeRange::Quarter => 5 * 60,
        TimeRange::Year => 30 * 60,
    })
}
