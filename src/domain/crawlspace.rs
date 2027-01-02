//! Findings about the space under the house: frost, leaks and damp.

use jiff::{SignedDuration, Timestamp};

use super::analysis::AnalysisSettings;
use super::climate::{Condition, CrawlspaceBounds, dew_point_c};
use super::comparison::{SensorOverview, join_names, shared_hours};
use super::insights::{Units, approximate_duration, local_moment, percent};

/// How much more one spot's dew point must rise than the others' to be worth a warning. It takes
/// about a tenth more water in the air, well beyond the sensors' noise.
const LEAK_DEW_POINT_RISE_C: f64 = 1.5;
/// The latest hours are compared with the ones before them. Short periods use their last quarter.
const LEAK_RECENT_HOURS: usize = 24;
const LEAK_BASELINE_HOURS: usize = 7 * 24;
const LEAK_MINIMUM_RECENT_HOURS: usize = 3;
/// Sensors silent for longer say nothing about the present.
const LEAK_MAXIMUM_SILENCE: SignedDuration = SignedDuration::from_hours(3);

pub(super) fn describe_freeze_risk(
    spots: &[&SensorOverview],
    units: Units,
    settings: &AnalysisSettings,
) -> Option<String> {
    let (coldest, temperature) = spots
        .iter()
        .filter_map(|s| Some((s, s.overview.summary.as_ref()?.temperature_c)))
        .min_by(|a, b| a.1.min.total_cmp(&b.1.min))?;
    (temperature.min < settings.limits.crawlspace.min_temperature_c).then(|| {
        format!(
            "{} dropped to {} on {}, cold enough to put pipes at risk of freezing.",
            coldest.sensor.name,
            units.temperature(temperature.min),
            local_moment(temperature.min_at, &settings.timezone),
        )
    })
}

/// A spot that gains moisture while the others don't. Dew points are compared because relative
/// humidity also rises when a spot merely gets colder, and comparing with the other spots cancels
/// out the weather.
pub(super) fn describe_possible_leak(spots: &[&SensorOverview], units: Units) -> Option<String> {
    let active: Vec<&SensorOverview> = spots.iter().copied().filter(|s| is_active(s)).collect();
    if active.len() < 2 {
        return None;
    }
    let hours: Vec<Timestamp> = shared_hours(&active).into_iter().collect();
    let recent_count = (hours.len() / 4).min(LEAK_RECENT_HOURS);
    if recent_count < LEAK_MINIMUM_RECENT_HOURS {
        return None;
    }
    let (earlier, recent) = hours.split_at(hours.len() - recent_count);
    let baseline = &earlier[earlier.len().saturating_sub(LEAK_BASELINE_HOURS)..];

    let rises: Vec<f64> = active
        .iter()
        .map(|s| average_dew_point(s, recent) - average_dew_point(s, baseline))
        .collect();
    let wettest = (0..rises.len()).max_by(|&a, &b| rises[a].total_cmp(&rises[b]))?;
    let rise = rises[wettest];
    let rise_elsewhere = (rises.iter().sum::<f64>() - rise) / (rises.len() - 1) as f64;
    let excess = rise - rise_elsewhere;
    // Without a rise of its own, the others have merely dried out.
    (excess >= LEAK_DEW_POINT_RISE_C && rise >= LEAK_DEW_POINT_RISE_C / 2.0).then(|| {
        format!(
            "{} gained more moisture than the rest of the crawlspace over the last {}: its dew point rose {} more. A leak nearby can cause that.",
            active[wettest].sensor.name,
            approximate_duration(active[wettest].overview.to.duration_since(recent[0])),
            units.temperature_difference(excess),
        )
    })
}

fn is_active(spot: &SensorOverview) -> bool {
    let last_reading = spot.overview.hourly.last().map(|b| b.last_reading_at);
    last_reading.is_some_and(|at| spot.overview.to.duration_since(at) <= LEAK_MAXIMUM_SILENCE)
}

/// `hours` is sorted, and the sensor recorded every one of them.
fn average_dew_point(spot: &SensorOverview, hours: &[Timestamp]) -> f64 {
    let total: f64 = spot
        .overview
        .hourly
        .iter()
        .filter(|b| hours.binary_search(&b.start).is_ok())
        .map(|b| dew_point_c(b.temperature_c.avg, b.humidity.avg))
        .sum();
    total / hours.len() as f64
}

struct Dampness<'a> {
    name: &'a str,
    /// Fraction of the time spent in damp air.
    share: f64,
    peak: f64,
}

pub(super) fn describe_dampness(
    spots: &[&SensorOverview],
    limits: &CrawlspaceBounds,
) -> Option<String> {
    let recorded: Vec<Dampness> = spots.iter().filter_map(|s| Dampness::of(s)).collect();
    let highest = recorded.iter().max_by(|a, b| a.peak.total_cmp(&b.peak))?;
    let limit = limits.max_humidity;
    if highest.peak <= limit {
        let subject = if recorded.len() == 1 { highest.name } else { "The crawlspace" };
        return Some(format!("{subject} stayed dry: humidity peaked at {:.0}%.", highest.peak));
    }
    let dampest = recorded.iter().max_by(|a, b| a.share.total_cmp(&b.share))?;
    if dampest.share == 0.0 {
        return Some(format!(
            "{} went above {limit:.0}% humidity at times, peaking at {:.1}%.",
            highest.name, highest.peak
        ));
    }
    let equally_damp: Vec<&Dampness> =
        recorded.iter().filter(|d| percent(d.share) == percent(dampest.share)).collect();
    let names: Vec<&str> = equally_damp.iter().map(|d| d.name).collect();
    let peak = equally_damp.iter().map(|d| d.peak).fold(dampest.peak, f64::max);
    let verb = if names.len() == 1 { "was" } else { "were" };
    let share = if dampest.share == 1.0 {
        "the whole time".to_owned()
    } else {
        format!("{} of the time", percent(dampest.share))
    };
    Some(format!(
        "{} {verb} damp {share}, with humidity above {limit:.0}% and peaking at {peak:.0}%. Mold can grow if that lasts.",
        join_names(&names),
    ))
}

impl<'a> Dampness<'a> {
    fn of(spot: &'a SensorOverview) -> Option<Self> {
        let summary = spot.overview.summary.as_ref()?;
        let damp = spot.overview.conditions.iter().find(|s| s.condition == Condition::Damp)?;
        Some(Self { name: &spot.sensor.name, share: damp.share, peak: summary.humidity.max })
    }
}

#[cfg(test)]
mod tests {
    use super::super::bucket::Bucket;
    use super::super::comparison::test_support::{hourly, overview_of, settings};
    use super::super::sensor::Placement;
    use super::*;

    fn spot(name: &str, buckets: Vec<Bucket>) -> SensorOverview {
        overview_of(name, Placement::Crawlspace, buckets)
    }

    /// Ten days of readings that change for the last day.
    fn changing(name: &str, before: (f64, f64), after: (f64, f64)) -> SensorOverview {
        let mut buckets = hourly((240, 24), before.0, before.1);
        buckets.extend(hourly((24, 0), after.0, after.1));
        spot(name, buckets)
    }

    fn leak(spots: &[SensorOverview]) -> Option<String> {
        describe_possible_leak(&spots.iter().collect::<Vec<_>>(), Units::Metric)
    }

    fn dampness(spots: &[SensorOverview]) -> String {
        let spots: Vec<_> = spots.iter().collect();
        describe_dampness(&spots, &CrawlspaceBounds::default()).unwrap()
    }

    #[test]
    fn warns_about_the_spot_that_alone_gains_moisture() {
        let text = leak(&[
            changing("East", (15.0, 50.0), (15.0, 51.0)),
            changing("West", (15.0, 50.0), (15.0, 65.0)),
            changing("North", (15.0, 52.0), (15.0, 52.0)),
        ])
        .unwrap();
        assert!(
            text.starts_with(
                "West gained more moisture than the rest of the crawlspace over the last 24 hours"
            ),
            "{text}"
        );
    }

    #[test]
    fn humid_weather_affects_every_spot_and_is_no_leak() {
        assert_eq!(
            leak(&[
                changing("East", (15.0, 50.0), (15.0, 70.0)),
                changing("West", (15.0, 52.0), (15.0, 73.0)),
            ]),
            None
        );
    }

    #[test]
    fn a_spot_that_only_gets_colder_is_no_leak() {
        // The same amount of water: 50% at 15 °C is about 69% at 10 °C.
        assert_eq!(
            leak(&[
                changing("East", (15.0, 50.0), (10.0, 69.0)),
                changing("West", (15.0, 50.0), (15.0, 50.0)),
            ]),
            None
        );
    }

    #[test]
    fn a_spot_that_stays_the_same_while_others_dry_out_is_no_leak() {
        assert_eq!(
            leak(&[
                changing("East", (15.0, 60.0), (15.0, 60.0)),
                changing("West", (15.0, 60.0), (15.0, 45.0)),
            ]),
            None
        );
    }

    #[test]
    fn leaks_need_enough_current_readings_from_two_spots() {
        let rising = || changing("West", (15.0, 50.0), (15.0, 70.0));
        assert_eq!(leak(&[]), None);
        assert_eq!(leak(&[rising()]), None);
        assert_eq!(leak(&[rising(), spot("New", hourly((8, 0), 15.0, 50.0))]), None);
        assert_eq!(leak(&[rising(), spot("Silent", hourly((240, 12), 15.0, 50.0))]), None);
    }

    #[test]
    fn warns_about_frost_with_the_coldest_moment() {
        let mut buckets = hourly((48, 0), 8.0, 50.0);
        buckets[36].temperature_c.min = 1.5;
        let (cold, mild) = (spot("West", buckets), spot("East", hourly((48, 0), 9.0, 50.0)));
        let describe =
            |spots: &[&SensorOverview]| describe_freeze_risk(spots, Units::Metric, &settings());
        assert_eq!(
            describe(&[&mild, &cold]).unwrap(),
            "West dropped to 1.5°C on Dec 20 at 12:00 AM, cold enough to put pipes at risk of freezing."
        );
        assert_eq!(describe(&[&mild]), None);
        assert_eq!(describe(&[]), None);
    }

    #[test]
    fn describes_how_damp_it_was() {
        let dry = || spot("East", hourly((48, 0), 15.0, 50.0));
        assert_eq!(dampness(&[dry()]), "East stayed dry: humidity peaked at 50%.");

        let mut buckets = hourly((48, 12), 15.0, 50.0);
        buckets.extend(hourly((12, 0), 15.0, 70.0));
        assert_eq!(
            dampness(&[dry(), spot("West", buckets)]),
            "West was damp 25% of the time, with humidity above 60% and peaking at 70%. Mold can grow if that lasts."
        );

        let mut spike = hourly((48, 0), 15.0, 55.0);
        spike[3].humidity.max = 60.4;
        assert_eq!(
            dampness(&[spot("West", spike)]),
            "West went above 60% humidity at times, peaking at 60.4%."
        );
    }

    #[test]
    fn says_nothing_about_damp_without_readings() {
        let empty = spot("East", Vec::new());
        assert_eq!(describe_dampness(&[&empty], &CrawlspaceBounds::default()), None);
    }
}
