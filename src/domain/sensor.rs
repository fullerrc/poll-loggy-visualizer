//! Which sensors exist, what people call them, and how often each one reports.

use jiff::SignedDuration;
use serde::{Deserialize, Serialize};

/// The identifier poll-loggy stores with a reading, such as a MAC address.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SensorId(String);

impl SensorId {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Hexadecimal addresses are written in either case.
    fn is_same_as(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sensor {
    pub id: SensorId,
    pub name: String,
    #[serde(skip)]
    pub poll_interval: SignedDuration,
}

/// What configuration knows about sensors. The database decides which of them exist.
#[derive(Debug, Clone)]
pub struct SensorCatalog {
    /// poll-loggy's first sensor, which has its own polling schedule.
    pub original: SensorId,
    pub original_poll_interval: SignedDuration,
    pub poll_interval: SignedDuration,
    /// In display order.
    pub names: Vec<(SensorId, String)>,
}

impl SensorCatalog {
    /// Names and orders the sensors: configured ones first, as listed, then the original, then the
    /// rest by identifier. Colors follow this order, so it must not depend on the readings.
    pub fn describe(&self, mut ids: Vec<SensorId>) -> Vec<Sensor> {
        ids.sort_by_cached_key(|id| {
            let listed = self.names.iter().position(|(named, _)| named.is_same_as(id));
            (listed.unwrap_or(usize::MAX), *id != self.original, id.clone())
        });
        ids.into_iter()
            .map(|id| Sensor {
                name: self.name_of(&id),
                poll_interval: if id == self.original {
                    self.original_poll_interval
                } else {
                    self.poll_interval
                },
                id,
            })
            .collect()
    }

    fn name_of(&self, id: &SensorId) -> String {
        let configured = self.names.iter().find(|(named, _)| named.is_same_as(id));
        configured.map_or_else(|| fallback_name(id.as_str()), |(_, name)| name.clone())
    }
}

/// The end of a hardware address is what tells two devices apart; other identifiers read fine.
fn fallback_name(id: &str) -> String {
    let octets: Vec<&str> = id.split(':').collect();
    let is_address = octets.len() >= 6
        && octets.iter().all(|o| o.len() == 2 && o.bytes().all(|b| b.is_ascii_hexdigit()));
    if is_address { format!("Sensor {}", octets[octets.len() - 2..].join(":")) } else { id.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEDROOM: &str = "AA:00:00:00:00:00:00:01";
    const GARAGE: &str = "AA:00:00:00:00:00:00:02";

    fn catalog(names: &[(&str, &str)]) -> SensorCatalog {
        SensorCatalog {
            original: SensorId::new("Office 01"),
            original_poll_interval: SignedDuration::from_mins(1),
            poll_interval: SignedDuration::from_mins(5),
            names: names.iter().map(|(id, name)| (SensorId::new(*id), (*name).into())).collect(),
        }
    }

    fn names(catalog: &SensorCatalog) -> Vec<String> {
        let ids = [GARAGE, "Office 01", BEDROOM].map(SensorId::new).to_vec();
        catalog.describe(ids).into_iter().map(|s| s.name).collect()
    }

    #[test]
    fn unnamed_sensors_are_still_recognizable() {
        assert_eq!(names(&catalog(&[])), ["Office 01", "Sensor 00:01", "Sensor 00:02"]);
    }

    #[test]
    fn configured_names_set_the_order_and_ignore_case() {
        let catalog = catalog(&[("aa:00:00:00:00:00:00:02", "Garage"), ("not seen yet", "Attic")]);
        assert_eq!(names(&catalog), ["Garage", "Office 01", "Sensor 00:01"]);
    }

    #[test]
    fn only_the_original_sensor_uses_its_own_schedule() {
        let sensors =
            catalog(&[]).describe(vec![SensorId::new("Office 01"), SensorId::new(BEDROOM)]);
        let minutes: Vec<_> = sensors.iter().map(|s| s.poll_interval.as_mins()).collect();
        assert_eq!(minutes, [1, 5]);
    }
}
