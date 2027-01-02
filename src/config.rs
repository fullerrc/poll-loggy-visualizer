//! Configuration from environment variables. Invalid values stop startup.

use std::fmt::Display;
use std::net::SocketAddr;
use std::str::FromStr;

use anyhow::{Context, Result, bail, ensure};
use jiff::SignedDuration;
use jiff::tz::TimeZone;

use crate::domain::analysis::AnalysisSettings;
use crate::domain::climate::{ComfortBounds, CrawlspaceBounds, Limits};
use crate::domain::sensor::{SensorCatalog, SensorId};
use crate::mongo::Collections;

pub const DEFAULT_BIND_ADDRESS: &str = "0.0.0.0:8080";

pub struct Config {
    pub bind_address: SocketAddr,
    pub mongodb_uri: String,
    pub collections: Collections,
    pub sensors: SensorCatalog,
    pub analysis: AnalysisSettings,
    pub auth_mode: AuthMode,
}

/// How visitors are identified. See `docs/AUTH.md` for adding an OIDC variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMode {
    None,
}

impl FromStr for AuthMode {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Self> {
        match text {
            "none" => Ok(Self::None),
            // Falling back to "none" here would silently expose a deployment meant to be private.
            other => bail!("unsupported mode {other:?}; only \"none\" is implemented"),
        }
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Blank values count as unset, because compose files pass undefined variables as "".
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let variables = Variables(|name: &str| lookup(name).filter(|v| !v.trim().is_empty()));
        Ok(Self {
            bind_address: bind_address(&variables)?,
            mongodb_uri: (variables.0)("MONGODB_URI").context("MONGODB_URI is required")?,
            collections: collections(&variables)?,
            sensors: sensors(&variables)?,
            analysis: AnalysisSettings {
                timezone: timezone(&variables)?,
                limits: Limits {
                    comfort: comfort_bounds(&variables)?,
                    crawlspace: crawlspace_bounds(&variables)?,
                },
            },
            auth_mode: variables.parse("AUTH_MODE", AuthMode::None)?,
        })
    }
}

struct Variables<F>(F);

impl<F: Fn(&str) -> Option<String>> Variables<F> {
    fn parse<T>(&self, name: &str, default: T) -> Result<T>
    where
        T: FromStr,
        T::Err: Display,
    {
        match (self.0)(name) {
            None => Ok(default),
            Some(text) => {
                text.trim().parse().map_err(|error| anyhow::anyhow!("{name} is invalid: {error}"))
            }
        }
    }
}

fn bind_address<F: Fn(&str) -> Option<String>>(variables: &Variables<F>) -> Result<SocketAddr> {
    variables.parse("BIND_ADDRESS", DEFAULT_BIND_ADDRESS.parse()?)
}

fn timezone<F: Fn(&str) -> Option<String>>(variables: &Variables<F>) -> Result<TimeZone> {
    let name: String = variables.parse("DISPLAY_TIMEZONE", "UTC".to_owned())?;
    TimeZone::get(&name).with_context(|| format!("DISPLAY_TIMEZONE is invalid: {name:?}"))
}

fn collections<F: Fn(&str) -> Option<String>>(variables: &Variables<F>) -> Result<Collections> {
    let collections = Collections {
        readings: variables.parse("MONGODB_COLLECTION", "envDataRecordV2".to_owned())?,
        original_readings: variables
            .parse("MONGODB_ORIGINAL_COLLECTION", "envDataRecord".to_owned())?,
    };
    // Before there were several sensors, MONGODB_COLLECTION named the original collection.
    ensure!(
        collections.readings != collections.original_readings,
        "MONGODB_COLLECTION and MONGODB_ORIGINAL_COLLECTION must differ; \
         MONGODB_COLLECTION is the one with sensor identifiers"
    );
    Ok(collections)
}

fn sensors<F: Fn(&str) -> Option<String>>(variables: &Variables<F>) -> Result<SensorCatalog> {
    Ok(SensorCatalog {
        original: SensorId::new(variables.parse("ORIGINAL_SENSOR_ID", "Office 01".to_owned())?),
        original_poll_interval: interval(variables, "POLL_INTERVAL_MS", 60_000)?,
        poll_interval: interval(variables, "GOVEE_POLL_INTERVAL_MS", 300_000)?,
        names: sensor_names(&variables.parse("SENSOR_NAMES", String::new())?)?,
        crawlspace: variables
            .parse("CRAWLSPACE_SENSORS", String::new())?
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(SensorId::new)
            .collect(),
    })
}

/// Parses `IDENTIFIER=Name, IDENTIFIER=Name`. Identifiers are often addresses full of colons.
fn sensor_names(text: &str) -> Result<Vec<(SensorId, String)>> {
    text.split(',')
        .filter(|entry| !entry.trim().is_empty())
        .map(|entry| {
            let (id, name) = entry
                .split_once('=')
                .map(|(id, name)| (id.trim(), name.trim()))
                .filter(|(id, name)| !id.is_empty() && !name.is_empty())
                .with_context(|| {
                    format!("SENSOR_NAMES is invalid: {:?} is not IDENTIFIER=Name", entry.trim())
                })?;
            Ok((SensorId::new(id), name.to_owned()))
        })
        .collect()
}

fn interval<F: Fn(&str) -> Option<String>>(
    variables: &Variables<F>,
    name: &str,
    default: u32,
) -> Result<SignedDuration> {
    let milliseconds: u32 = variables.parse(name, default)?;
    ensure!(milliseconds > 0, "{name} must be positive");
    Ok(SignedDuration::from_millis(milliseconds.into()))
}

fn comfort_bounds<F: Fn(&str) -> Option<String>>(
    variables: &Variables<F>,
) -> Result<ComfortBounds> {
    let default = ComfortBounds::default();
    let bounds = ComfortBounds {
        min_temperature_c: variables.parse("COMFORT_MIN_TEMP_C", default.min_temperature_c)?,
        max_temperature_c: variables.parse("COMFORT_MAX_TEMP_C", default.max_temperature_c)?,
        min_humidity: variables.parse("COMFORT_MIN_HUMIDITY", default.min_humidity)?,
        max_humidity: variables.parse("COMFORT_MAX_HUMIDITY", default.max_humidity)?,
    };
    ensure!(
        bounds.min_temperature_c < bounds.max_temperature_c
            && bounds.min_humidity < bounds.max_humidity,
        "each COMFORT_MIN_* must be below its COMFORT_MAX_*"
    );
    Ok(bounds)
}

fn crawlspace_bounds<F: Fn(&str) -> Option<String>>(
    variables: &Variables<F>,
) -> Result<CrawlspaceBounds> {
    let default = CrawlspaceBounds::default();
    Ok(CrawlspaceBounds {
        max_humidity: variables.parse("CRAWLSPACE_MAX_HUMIDITY", default.max_humidity)?,
        min_temperature_c: variables.parse("CRAWLSPACE_MIN_TEMP_C", default.min_temperature_c)?,
    })
}

/// The address a health check inside the same container should call.
pub fn local_port_from_env() -> Result<u16> {
    let variables = Variables(|name: &str| std::env::var(name).ok().filter(|v| !v.is_empty()));
    Ok(bind_address(&variables)?.port())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(variables: &[(&str, &str)]) -> Result<Config> {
        Config::from_lookup(|name| {
            variables.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned())
        })
    }

    fn error_with(name: &str, value: &str) -> String {
        load(&[("MONGODB_URI", "mongodb://db/x"), (name, value)]).err().unwrap().to_string()
    }

    #[test]
    fn only_the_database_uri_is_required() {
        let config = load(&[("MONGODB_URI", "mongodb://db/pollloggy")]).unwrap();
        assert_eq!(config.bind_address.port(), 8080);
        assert_eq!(config.collections.readings, "envDataRecordV2");
        assert_eq!(config.collections.original_readings, "envDataRecord");
        assert_eq!(config.sensors.original, SensorId::new("Office 01"));
        assert_eq!(config.sensors.original_poll_interval, SignedDuration::from_mins(1));
        assert_eq!(config.sensors.poll_interval, SignedDuration::from_mins(5));
        assert_eq!(config.auth_mode, AuthMode::None);
        assert!(load(&[]).is_err());
    }

    #[test]
    fn blank_values_fall_back_to_defaults() {
        let config = load(&[("MONGODB_URI", "mongodb://db/x"), ("DISPLAY_TIMEZONE", " ")]).unwrap();
        assert_eq!(config.analysis.timezone, TimeZone::UTC);
        assert!(load(&[("MONGODB_URI", "")]).is_err());
    }

    #[test]
    fn invalid_values_are_reported_by_name() {
        for (name, value) in [
            ("BIND_ADDRESS", "nowhere"),
            ("DISPLAY_TIMEZONE", "Mars/Olympus"),
            ("POLL_INTERVAL_MS", "0"),
            ("GOVEE_POLL_INTERVAL_MS", "0"),
            ("SENSOR_NAMES", "AA:BB"),
            ("SENSOR_NAMES", "AA:BB="),
            // Set before MONGODB_COLLECTION meant the collection with several sensors.
            ("MONGODB_COLLECTION", "envDataRecord"),
            ("COMFORT_MIN_TEMP_C", "warm"),
            ("CRAWLSPACE_MAX_HUMIDITY", "wet"),
        ] {
            assert!(error_with(name, value).contains(name), "{name}");
        }
    }

    #[test]
    fn sensor_names_keep_their_order() {
        let names = sensor_names("AA:01=Living room, Office 01 = Office,").unwrap();
        let expected = [("AA:01", "Living room"), ("Office 01", "Office")];
        assert_eq!(names, expected.map(|(id, name)| (SensorId::new(id), name.to_owned())));
    }

    #[test]
    fn crawlspace_sensors_are_listed_by_identifier() {
        let uri = ("MONGODB_URI", "mongodb://db/x");
        let config = load(&[uri, ("CRAWLSPACE_SENSORS", "AA:01, AA:02,")]).unwrap();
        assert_eq!(config.sensors.crawlspace, ["AA:01", "AA:02"].map(SensorId::new));
        assert!(load(&[uri]).unwrap().sensors.crawlspace.is_empty());
    }

    #[test]
    fn inverted_comfort_bounds_are_rejected() {
        assert!(error_with("COMFORT_MIN_TEMP_C", "40").contains("COMFORT_MIN_"));
    }

    #[test]
    fn unknown_auth_modes_never_fall_back_to_open_access() {
        assert!(error_with("AUTH_MODE", "oidc").contains("AUTH_MODE"));
    }
}
