//! The use cases behind the web API.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::{Duration, Instant};

use futures_util::future::try_join_all;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use tokio::sync::Mutex;

use crate::domain::analysis::{AnalysisSettings, Overview, analyze};
use crate::domain::climate::{Condition, PressureTrend, dew_point_c};
use crate::domain::comparison::SensorOverview;
use crate::domain::range::{TimeRange, Window};
use crate::domain::reading::Reading;
use crate::domain::sensor::{Sensor, SensorCatalog, SensorId};
use crate::store::{ReadingStore, StoreError};

const TREND_INTERVAL: SignedDuration = SignedDuration::from_hours(3);
/// How much older than three hours the comparison reading may be.
const TREND_TOLERANCE: SignedDuration = SignedDuration::from_mins(30);
const MINIMUM_STALENESS: SignedDuration = SignedDuration::from_mins(3);

#[derive(Debug, Serialize)]
pub struct SensorStatus {
    #[serde(flatten)]
    pub sensor: Sensor,
    /// `None` until the sensor has stored a plausible reading.
    pub current: Option<CurrentConditions>,
}

#[derive(Debug, Serialize)]
pub struct CurrentConditions {
    pub recorded_at: Timestamp,
    pub temperature_c: f64,
    pub humidity: f64,
    pub pressure_hpa: Option<f64>,
    pub dew_point_c: f64,
    pub condition: Condition,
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
    catalog: SensorCatalog,
    settings: AnalysisSettings,
    /// Holds entries for existing sensors only, so visitors can't make it grow.
    overviews: StdMutex<HashMap<(SensorId, TimeRange), CacheSlot>>,
}

/// One lock per entry: concurrent visitors wait for a single aggregation instead of each starting
/// their own.
type CacheSlot = Arc<Mutex<Option<CachedOverview>>>;

struct CachedOverview {
    computed_at: Instant,
    overview: Arc<Overview>,
}

impl Dashboard {
    pub fn new(
        store: Arc<dyn ReadingStore>,
        catalog: SensorCatalog,
        settings: AnalysisSettings,
    ) -> Self {
        Self { store, catalog, settings, overviews: StdMutex::default() }
    }

    pub fn settings(&self) -> &AnalysisSettings {
        &self.settings
    }

    pub async fn check_store(&self) -> Result<(), StoreError> {
        self.store.ping().await
    }

    /// Every sensor in display order, with its latest conditions.
    pub async fn sensors(&self, now: Timestamp) -> Result<Vec<SensorStatus>, StoreError> {
        let sensors = self.known_sensors().await?;
        try_join_all(sensors.into_iter().map(|sensor| async move {
            let current = self.current_conditions(&sensor, now).await?;
            Ok(SensorStatus { sensor, current })
        }))
        .await
    }

    /// `None` when there is no such sensor.
    pub async fn overview(
        &self,
        id: &SensorId,
        range: TimeRange,
        now: Timestamp,
    ) -> Result<Option<SensorOverview>, StoreError> {
        let Some(sensor) = self.known_sensors().await?.into_iter().find(|s| s.id == *id) else {
            return Ok(None);
        };
        self.sensor_overview(sensor, range, now).await.map(Some)
    }

    /// All sensors over the same period, in display order.
    pub async fn comparison(
        &self,
        range: TimeRange,
        now: Timestamp,
    ) -> Result<Vec<SensorOverview>, StoreError> {
        let sensors = self.known_sensors().await?;
        try_join_all(sensors.into_iter().map(|s| self.sensor_overview(s, range, now))).await
    }

    async fn known_sensors(&self) -> Result<Vec<Sensor>, StoreError> {
        Ok(self.catalog.describe(self.store.sensor_ids().await?))
    }

    async fn current_conditions(
        &self,
        sensor: &Sensor,
        now: Timestamp,
    ) -> Result<Option<CurrentConditions>, StoreError> {
        let Some(latest) = self.store.latest_at(&sensor.id, now).await? else {
            return Ok(None);
        };
        let stale_after = (sensor.poll_interval * 3).max(MINIMUM_STALENESS);
        Ok(Some(CurrentConditions {
            recorded_at: latest.recorded_at,
            temperature_c: latest.temperature_c,
            humidity: latest.humidity,
            pressure_hpa: latest.pressure_hpa,
            dew_point_c: dew_point_c(latest.temperature_c, latest.humidity),
            condition: self.settings.limits.classify(
                sensor.placement,
                latest.temperature_c,
                latest.humidity,
            ),
            stale: now.duration_since(latest.recorded_at) > stale_after,
            pressure_change: self.pressure_change(sensor, &latest).await?,
        }))
    }

    async fn pressure_change(
        &self,
        sensor: &Sensor,
        latest: &Reading,
    ) -> Result<Option<PressureChange>, StoreError> {
        let Some(pressure_now) = latest.pressure_hpa else {
            return Ok(None);
        };
        let reference_time = latest.recorded_at - TREND_INTERVAL;
        let earlier = self.store.latest_at(&sensor.id, reference_time).await?;
        Ok(earlier
            .filter(|r| reference_time.duration_since(r.recorded_at) <= TREND_TOLERANCE)
            .and_then(|r| r.pressure_hpa)
            .map(|pressure_then| PressureChange::of(pressure_now - pressure_then)))
    }

    async fn sensor_overview(
        &self,
        sensor: Sensor,
        range: TimeRange,
        now: Timestamp,
    ) -> Result<SensorOverview, StoreError> {
        let slot = self.cache_slot(&sensor.id, range);
        let mut cached = slot.lock().await;
        if let Some(entry) = &*cached
            && entry.computed_at.elapsed() < cache_lifetime(range)
        {
            return Ok(SensorOverview { sensor, overview: entry.overview.clone() });
        }
        let step = range.analysis_step(sensor.poll_interval);
        let window = Window::ending_at(now, range, step);
        let history = self.store.history(&sensor.id, window, step).await?;
        let overview = Arc::new(analyze(&history, range, window, &sensor, &self.settings));
        *cached = Some(CachedOverview { computed_at: Instant::now(), overview: overview.clone() });
        Ok(SensorOverview { sensor, overview })
    }

    fn cache_slot(&self, id: &SensorId, range: TimeRange) -> CacheSlot {
        let mut slots = self.overviews.lock().unwrap_or_else(PoisonError::into_inner);
        slots.entry((id.clone(), range)).or_default().clone()
    }
}

impl PressureChange {
    fn of(hpa: f64) -> Self {
        Self { hpa, trend: PressureTrend::from_three_hour_change(hpa) }
    }
}

/// Long ranges cost more to compute and change less from one minute to the next.
fn cache_lifetime(range: TimeRange) -> Duration {
    Duration::from_secs(match range {
        TimeRange::Day | TimeRange::Week => 60,
        TimeRange::Month | TimeRange::Quarter => 5 * 60,
        TimeRange::Year => 30 * 60,
    })
}
