//! Meteorological formulas, and what counts as good or bad conditions.

use serde::Serialize;

use super::sensor::Placement;

/// Dew point by the Magnus formula (Sonntag coefficients), good to about 0.4 °C indoors.
///
/// Relative humidity is floored at 1 % because the logarithm diverges at zero.
pub fn dew_point_c(temperature_c: f64, humidity: f64) -> f64 {
    const B: f64 = 17.62;
    const C: f64 = 243.12;
    let gamma = (humidity.max(1.0) / 100.0).ln() + B * temperature_c / (C + temperature_c);
    C * gamma / (B - gamma)
}

/// How pressure moved over about three hours, the interval barometers are traditionally read at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PressureTrend {
    FallingFast,
    Falling,
    Steady,
    Rising,
    RisingFast,
}

impl PressureTrend {
    pub fn from_three_hour_change(change_hpa: f64) -> Self {
        match change_hpa {
            c if c <= -3.5 => Self::FallingFast,
            c if c <= -1.0 => Self::Falling,
            c if c < 1.0 => Self::Steady,
            c if c < 3.5 => Self::Rising,
            _ => Self::RisingFast,
        }
    }
}

/// What the readings are judged by, depending on where the sensor is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Limits {
    pub comfort: ComfortBounds,
    pub crawlspace: CrawlspaceBounds,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComfortBounds {
    pub min_temperature_c: f64,
    pub max_temperature_c: f64,
    pub min_humidity: f64,
    pub max_humidity: f64,
}

impl Default for ComfortBounds {
    fn default() -> Self {
        Self {
            min_temperature_c: 20.0,
            max_temperature_c: 25.5,
            min_humidity: 30.0,
            max_humidity: 60.0,
        }
    }
}

/// Nobody lives in a crawlspace. What matters there is mold and frozen pipes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct CrawlspaceBounds {
    /// Mold can grow where the air stays more humid than this.
    pub max_humidity: f64,
    /// Above freezing, because pipes can be colder than the air around the sensor.
    pub min_temperature_c: f64,
}

impl Default for CrawlspaceBounds {
    fn default() -> Self {
        Self { max_humidity: 60.0, min_temperature_c: 3.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    Comfortable,
    TooCold,
    TooWarm,
    TooDry,
    TooHumid,
    Dry,
    Damp,
    FreezeRisk,
}

impl Condition {
    /// The good one comes first.
    pub fn possible_in(placement: Placement) -> &'static [Self] {
        match placement {
            Placement::Room => {
                &[Self::Comfortable, Self::TooCold, Self::TooWarm, Self::TooDry, Self::TooHumid]
            }
            Placement::Crawlspace => &[Self::Dry, Self::Damp, Self::FreezeRisk],
        }
    }
}

impl Limits {
    pub fn classify(&self, placement: Placement, temperature_c: f64, humidity: f64) -> Condition {
        match placement {
            Placement::Room => self.comfort.classify(temperature_c, humidity),
            Placement::Crawlspace => self.crawlspace.classify(temperature_c, humidity),
        }
    }
}

impl CrawlspaceBounds {
    /// Freezing wins because it does damage within hours.
    fn classify(&self, temperature_c: f64, humidity: f64) -> Condition {
        if temperature_c < self.min_temperature_c {
            Condition::FreezeRisk
        } else if humidity > self.max_humidity {
            Condition::Damp
        } else {
            Condition::Dry
        }
    }
}

impl ComfortBounds {
    /// Every condition gets exactly one label. Temperature wins because people notice it first.
    pub fn classify(&self, temperature_c: f64, humidity: f64) -> Condition {
        if temperature_c < self.min_temperature_c {
            Condition::TooCold
        } else if temperature_c > self.max_temperature_c {
            Condition::TooWarm
        } else if humidity < self.min_humidity {
            Condition::TooDry
        } else if humidity > self.max_humidity {
            Condition::TooHumid
        } else {
            Condition::Comfortable
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dew_point_matches_published_values() {
        assert!((dew_point_c(25.0, 50.0) - 13.9).abs() < 0.1);
        assert!((dew_point_c(20.0, 100.0) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn dew_point_is_finite_at_zero_humidity() {
        assert!(dew_point_c(20.0, 0.0).is_finite());
    }

    #[test]
    fn pressure_trend_boundaries() {
        use PressureTrend::*;
        for (change, expected) in [
            (-3.5, FallingFast),
            (-3.4, Falling),
            (-1.0, Falling),
            (-0.9, Steady),
            (0.9, Steady),
            (1.0, Rising),
            (3.4, Rising),
            (3.5, RisingFast),
        ] {
            assert_eq!(PressureTrend::from_three_hour_change(change), expected, "{change}");
        }
    }

    #[test]
    fn comfort_bounds_are_inclusive() {
        let bounds = ComfortBounds::default();
        assert_eq!(bounds.classify(20.0, 30.0), Condition::Comfortable);
        assert_eq!(bounds.classify(25.5, 60.0), Condition::Comfortable);
    }

    #[test]
    fn temperature_takes_precedence_over_humidity() {
        let bounds = ComfortBounds::default();
        assert_eq!(bounds.classify(10.0, 90.0), Condition::TooCold);
        assert_eq!(bounds.classify(30.0, 10.0), Condition::TooWarm);
        assert_eq!(bounds.classify(22.0, 10.0), Condition::TooDry);
        assert_eq!(bounds.classify(22.0, 90.0), Condition::TooHumid);
    }
    #[test]
    fn a_crawlspace_is_judged_by_damp_and_frost_instead_of_comfort() {
        let classify = |t, h| Limits::default().classify(Placement::Crawlspace, t, h);
        assert_eq!(classify(12.0, 60.0), Condition::Dry);
        assert_eq!(classify(12.0, 60.5), Condition::Damp);
        assert_eq!(classify(3.0, 50.0), Condition::Dry);
        assert_eq!(classify(2.9, 90.0), Condition::FreezeRisk);
        assert_eq!(Limits::default().classify(Placement::Room, 12.0, 50.0), Condition::TooCold);
    }
}
