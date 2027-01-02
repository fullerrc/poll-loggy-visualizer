use jiff::Timestamp;

/// Physical limits of common hobbyist sensors (the BME280 family). Anything outside them is a
/// sensor or transport fault rather than weather, for example a zero-filled record.
pub const PLAUSIBLE_TEMPERATURE_C: (f64, f64) = (-40.0, 85.0);
/// Air is never perfectly dry, so a humidity of zero marks a record without measurements.
pub const PLAUSIBLE_HUMIDITY: (f64, f64) = (1.0, 100.0);
pub const PLAUSIBLE_PRESSURE_HPA: (f64, f64) = (300.0, 1100.0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub recorded_at: Timestamp,
    pub temperature_c: f64,
    pub humidity: f64,
    /// Absent for sensors without a barometer.
    pub pressure_hpa: Option<f64>,
}
