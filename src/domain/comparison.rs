//! Plain-language findings across several sensors.

use std::collections::BTreeSet;
use std::sync::Arc;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

use super::analysis::{AnalysisSettings, Gap, Overview, weighted_average};
use super::bucket::Bucket;
use super::climate::Condition;
use super::crawlspace;
use super::insights::{
    NOTICEABLE_TEMPERATURE_C, Units, approximate_duration, local_moment, main_discomfort, percent,
};
use super::sensor::{Placement, Sensor};

/// Below this, a difference in relative humidity is within the sensors' tolerance.
const NOTICEABLE_HUMIDITY: f64 = 3.0;

#[derive(Debug, Clone, Serialize)]
pub struct SensorOverview {
    #[serde(flatten)]
    pub sensor: Sensor,
    #[serde(flatten)]
    pub overview: Arc<Overview>,
}

/// Averages over the hours that every one of these sensors recorded. Anything else would compare,
/// say, a month in one room with a single cold day in another.
struct SharedPeriod<'a> {
    hours: usize,
    averages: Vec<SensorAverage<'a>>,
}

struct SensorAverage<'a> {
    name: &'a str,
    temperature_c: f64,
    humidity: f64,
}

pub fn describe_comparison(
    sensors: &[SensorOverview],
    units: Units,
    settings: &AnalysisSettings,
) -> Vec<String> {
    let (rooms, crawlspace): (Vec<_>, Vec<_>) =
        sensors.iter().partition(|s| s.sensor.placement == Placement::Room);
    let mut insights = Vec::new();
    insights.extend(crawlspace::describe_freeze_risk(&crawlspace, units, settings));
    insights.extend(crawlspace::describe_possible_leak(&crawlspace, units));
    if let Some(shared) = SharedPeriod::find(sensors) {
        insights.push(describe_temperatures(&shared, units));
        insights.extend(describe_humidity(&shared));
        insights.extend(describe_basis(&shared, sensors));
    }
    insights.extend(describe_least_comfortable(&rooms));
    insights.extend(crawlspace::describe_dampness(&crawlspace, &settings.limits.crawlspace));
    insights.extend(describe_longest_outage(sensors, &settings.timezone));
    insights
}

impl<'a> SharedPeriod<'a> {
    fn find(sensors: &'a [SensorOverview]) -> Option<Self> {
        let mut candidates: Vec<&SensorOverview> =
            sensors.iter().filter(|s| !s.overview.hourly.is_empty()).collect();
        while candidates.len() >= 2 {
            let hours = shared_hours(&candidates);
            if !hours.is_empty() {
                let averages =
                    candidates.iter().filter_map(|s| SensorAverage::over(&hours, s)).collect();
                return Some(Self { hours: hours.len(), averages });
            }
            // A retired sensor must not prevent comparing the others.
            let longest_silent = (0..candidates.len())
                .min_by_key(|&i| candidates[i].overview.hourly.last().map(|b| b.start))?;
            candidates.remove(longest_silent);
        }
        None
    }

    fn extremes(&self, metric: impl Fn(&SensorAverage) -> f64) -> Option<[&SensorAverage<'a>; 2]> {
        let compare = |a: &&SensorAverage, b: &&SensorAverage| metric(a).total_cmp(&metric(b));
        Some([self.averages.iter().min_by(compare)?, self.averages.iter().max_by(compare)?])
    }
}

pub(super) fn shared_hours(sensors: &[&SensorOverview]) -> BTreeSet<Timestamp> {
    sensors
        .iter()
        .map(|s| s.overview.hourly.iter().map(|b| b.start).collect::<BTreeSet<_>>())
        .reduce(|shared, hours| &shared & &hours)
        .unwrap_or_default()
}

impl<'a> SensorAverage<'a> {
    fn over(hours: &BTreeSet<Timestamp>, sensor: &'a SensorOverview) -> Option<Self> {
        let shared =
            || sensor.overview.hourly.iter().filter(|b: &&Bucket| hours.contains(&b.start));
        Some(Self {
            name: &sensor.sensor.name,
            temperature_c: weighted_average(shared(), |b| Some(b.temperature_c))?,
            humidity: weighted_average(shared(), |b| Some(b.humidity))?,
        })
    }
}

fn describe_temperatures(shared: &SharedPeriod, units: Units) -> String {
    match shared.extremes(|s| s.temperature_c) {
        Some([coolest, warmest])
            if warmest.temperature_c - coolest.temperature_c >= NOTICEABLE_TEMPERATURE_C =>
        {
            format!(
                "{} was warmest, averaging {}. {} was coolest at {}, a difference of {}.",
                warmest.name,
                units.temperature(warmest.temperature_c),
                coolest.name,
                units.temperature(coolest.temperature_c),
                units.temperature_difference(warmest.temperature_c - coolest.temperature_c),
            )
        }
        _ => "All sensors averaged about the same temperature.".to_owned(),
    }
}

fn describe_humidity(shared: &SharedPeriod) -> Option<String> {
    let [driest, dampest] = shared.extremes(|s| s.humidity)?;
    (dampest.humidity - driest.humidity >= NOTICEABLE_HUMIDITY).then(|| {
        format!(
            "{} had the most humid air, averaging {:.0}%. {} had the driest at {:.0}%.",
            dampest.name, dampest.humidity, driest.name, driest.humidity
        )
    })
}

/// Says so when the averages above cover clearly less than the chart does.
fn describe_basis(shared: &SharedPeriod, sensors: &[SensorOverview]) -> Option<String> {
    let recorded = sensors.iter().map(|s| s.overview.hourly.len()).max()?;
    let count = shared.averages.len();
    if count == sensors.len() && shared.hours * 10 >= recorded * 9 {
        return None;
    }
    let who = if count == sensors.len() {
        if count == 2 { "both sensors".to_owned() } else { format!("all {count} sensors") }
    } else {
        format!("{count} of the {} sensors", sensors.len())
    };
    let length = match shared.hours {
        1 => "1 hour".to_owned(),
        hours => approximate_duration(SignedDuration::from_hours(hours as i64)),
    };
    Some(format!("These averages cover the {length} that {who} recorded."))
}

fn describe_least_comfortable(rooms: &[&SensorOverview]) -> Option<String> {
    let shares: Vec<(&SensorOverview, f64)> =
        rooms.iter().filter_map(|s| Some((*s, comfortable_share(s)?))).collect();
    let (least, comfortable) = *shares.iter().min_by(|a, b| a.1.total_cmp(&b.1))?;
    let Some(problem) = main_discomfort(&least.overview.conditions) else {
        let names: Vec<&str> = shares.iter().map(|(s, _)| s.sensor.name.as_str()).collect();
        return Some(format!("{} stayed in the comfort range the whole time.", join_names(&names)));
    };
    let equally_uncomfortable: Vec<&str> = shares
        .iter()
        .filter(|(s, share)| {
            percent(*share) == percent(comfortable)
                && main_discomfort(&s.overview.conditions) == Some(problem)
        })
        .map(|(s, _)| s.sensor.name.as_str())
        .collect();
    let verb = if equally_uncomfortable.len() == 1 { "was" } else { "were" };
    let names = join_names(&equally_uncomfortable);
    Some(if comfortable == 0.0 {
        format!("{names} {verb} never in the comfort range, mostly because it was {problem}.")
    } else {
        let rank = if shares.len() == 1 { "" } else { "least often, " };
        format!(
            "{names} {verb} in the comfort range {rank}{} of the time. Otherwise it was mostly {problem}.",
            percent(comfortable),
        )
    })
}

pub(super) fn join_names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn comfortable_share(sensor: &SensorOverview) -> Option<f64> {
    let shares = &sensor.overview.conditions;
    shares.iter().find(|s| s.condition == Condition::Comfortable).map(|s| s.share)
}

fn describe_longest_outage(sensors: &[SensorOverview], timezone: &TimeZone) -> Option<String> {
    let longest =
        sensors.iter().flat_map(|s| &s.overview.quality.gaps).max_by_key(|gap| gap.duration())?;
    let affected: Vec<&str> = sensors
        .iter()
        .filter(|s| s.overview.quality.gaps.iter().any(|gap| is_same_outage(gap, longest)))
        .map(|s| s.sensor.name.as_str())
        .collect();
    let who = if affected.len() == sensors.len() && sensors.len() > 1 {
        "any sensor".to_owned()
    } else {
        join_names(&affected)
    };
    Some(format!(
        "The longest interruption was {} without readings from {who}, starting {}.",
        approximate_duration(longest.duration()),
        local_moment(longest.from, timezone),
    ))
}

/// When poll-loggy itself stops, every sensor goes silent at nearly the same moment.
fn is_same_outage(gap: &Gap, longest: &Gap) -> bool {
    let overlap = gap.to.min(longest.to).duration_since(gap.from.max(longest.from));
    overlap.as_secs_f64() >= 0.9 * longest.duration().as_secs_f64()
}

#[cfg(test)]
pub mod test_support {
    use super::super::analysis::{History, analyze};
    use super::super::bucket::test_support::bucket;
    use super::super::climate::Limits;
    use super::super::range::{TimeRange, Window};
    use super::super::sensor::test_support::sensor;
    use super::*;

    pub fn now() -> Timestamp {
        "2026-12-20T12:00:00Z".parse().unwrap()
    }

    pub fn settings() -> AnalysisSettings {
        AnalysisSettings { timezone: TimeZone::UTC, limits: Limits::default() }
    }

    /// Hourly readings that start and end the given numbers of hours ago.
    pub fn hourly(hours_ago: (i64, i64), temperature_c: f64, humidity: f64) -> Vec<Bucket> {
        (hours_ago.1..hours_ago.0)
            .rev()
            .map(|h| bucket(now() - SignedDuration::from_hours(h + 1), temperature_c, humidity))
            .collect()
    }

    pub fn overview_of(name: &str, placement: Placement, buckets: Vec<Bucket>) -> SensorOverview {
        let window = Window::ending_at(now(), TimeRange::Month, SignedDuration::from_hours(1));
        let history = History { buckets, rejected_readings: 0 };
        let sensor = sensor(name, placement, SignedDuration::from_mins(1));
        let overview = analyze(&history, TimeRange::Month, window, &sensor, &settings());
        SensorOverview { sensor, overview: Arc::new(overview) }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{hourly, now, settings};
    use super::*;

    fn sensor(name: &str, hours_ago: (i64, i64), temperature_c: f64) -> SensorOverview {
        overview_of(name, hourly(hours_ago, temperature_c, 45.0))
    }

    fn overview_of(name: &str, buckets: Vec<Bucket>) -> SensorOverview {
        test_support::overview_of(name, Placement::Room, buckets)
    }

    fn describe(sensors: &[SensorOverview]) -> Vec<String> {
        describe_comparison(sensors, Units::Metric, &settings())
    }

    #[test]
    fn names_the_extremes_and_the_least_comfortable() {
        let insights = describe(&[
            sensor("Office", (48, 0), 24.0),
            sensor("Hall", (48, 0), 21.0),
            sensor("Bedroom", (48, 0), 18.0),
        ]);
        assert_eq!(
            insights,
            [
                "Office was warmest, averaging 24.0°C. Bedroom was coolest at 18.0°C, a difference of 6.0°C.",
                "Bedroom was never in the comfort range, mostly because it was too cold.",
            ]
        );
    }

    #[test]
    fn compares_only_the_hours_all_sensors_recorded() {
        let mut office = sensor("Office", (100, 0), 30.0);
        let recent = now() - SignedDuration::from_hours(10);
        let mut buckets = office.overview.hourly.clone();
        for bucket in buckets.iter_mut().filter(|b| b.start >= recent) {
            bucket.temperature_c.avg = 21.0;
        }
        office = overview_of("Office", buckets);

        let insights = describe(&[office, sensor("Bedroom", (10, 0), 20.0)]);

        assert!(insights[0].contains("averaging 21.0°C"), "{}", insights[0]);
        assert_eq!(insights[1], "These averages cover the 10 hours that both sensors recorded.");
    }

    #[test]
    fn a_retired_sensor_does_not_prevent_a_comparison() {
        let insights = describe(&[
            sensor("Retired", (400, 300), 5.0),
            sensor("Office", (48, 0), 24.0),
            sensor("Bedroom", (48, 0), 21.0),
        ]);
        assert!(insights[0].starts_with("Office was warmest"), "{}", insights[0]);
        assert!(insights[1].contains("2 of the 3 sensors"), "{}", insights[1]);
    }

    #[test]
    fn says_nothing_without_readings() {
        assert!(describe(&[sensor("Office", (0, 0), 20.0)]).is_empty());
        assert!(describe(&[]).is_empty());
    }

    #[test]
    fn reports_the_longest_interruption_with_its_sensor() {
        let mut buckets = sensor("Hall", (48, 20), 22.0).overview.hourly.clone();
        buckets.extend(sensor("Hall", (10, 0), 22.0).overview.hourly.clone());
        let insights = describe(&[sensor("Office", (48, 0), 22.0), overview_of("Hall", buckets)]);
        assert_eq!(
            insights.last().unwrap(),
            "The longest interruption was 10 hours without readings from Hall, starting Dec 19 at 3:59 PM."
        );
    }

    #[test]
    fn sensors_that_share_a_problem_are_named_together() {
        let silent_together = |name, temperature| {
            let mut buckets = sensor(name, (48, 20), temperature).overview.hourly.clone();
            buckets.extend(sensor(name, (10, 0), temperature).overview.hourly.clone());
            overview_of(name, buckets)
        };
        let insights = describe(&[
            silent_together("Office", 22.0),
            silent_together("Hall", 18.0),
            silent_together("Bedroom", 18.0),
        ]);
        assert_eq!(
            insights[1..],
            [
                "Hall and Bedroom were never in the comfort range, mostly because it was too cold.",
                "The longest interruption was 10 hours without readings from any sensor, starting Dec 19 at 3:59 PM.",
            ]
        );
    }
    #[test]
    fn a_single_room_is_not_ranked() {
        let mut buckets = hourly((48, 12), 22.0, 45.0);
        buckets.extend(hourly((12, 0), 18.0, 45.0));
        assert_eq!(
            describe(&[overview_of("Office", buckets)]),
            ["Office was in the comfort range 75% of the time. Otherwise it was mostly too cold."]
        );
    }

    #[test]
    fn a_crawlspace_is_not_judged_by_comfort() {
        let crawlspace = |name| {
            test_support::overview_of(name, Placement::Crawlspace, hourly((48, 0), 15.0, 52.0))
        };
        let insights =
            describe(&[sensor("Office", (48, 0), 22.0), crawlspace("East"), crawlspace("West")]);
        assert_eq!(
            insights[2..],
            [
                "Office stayed in the comfort range the whole time.",
                "The crawlspace stayed dry: humidity peaked at 52%.",
            ]
        );
    }
}
