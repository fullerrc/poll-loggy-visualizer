//! Plain-language findings, most useful first.

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

use super::analysis::{AnalysisSettings, ConditionShare, DataQuality, PatternCell, Summary};
use super::climate::Condition;
use super::comparison::SensorOverview;
use super::crawlspace;
use super::range::TimeRange;
use super::sensor::Placement;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Units {
    #[default]
    Imperial,
    Metric,
}

impl Units {
    pub(super) fn temperature(self, celsius: f64) -> String {
        match self {
            Self::Imperial => format!("{:.1}°F", celsius * 1.8 + 32.0),
            Self::Metric => format!("{celsius:.1}°C"),
        }
    }

    pub(super) fn temperature_difference(self, celsius: f64) -> String {
        match self {
            Self::Imperial => format!("{:.1}°F", celsius * 1.8),
            Self::Metric => format!("{celsius:.1}°C"),
        }
    }
}

/// Below this, a difference is sensor noise rather than news.
pub(super) const NOTICEABLE_TEMPERATURE_C: f64 = 0.3;

pub fn describe(
    described: &SensorOverview,
    units: Units,
    settings: &AnalysisSettings,
) -> Vec<String> {
    let overview = &described.overview;
    let Some(summary) = &overview.summary else {
        return Vec::new();
    };
    let (warning, condition) = match described.sensor.placement {
        Placement::Room => (None, describe_comfort(&overview.conditions)),
        Placement::Crawlspace => (
            crawlspace::describe_freeze_risk(&[described], units, settings),
            crawlspace::describe_dampness(&[described], &settings.limits.crawlspace),
        ),
    };
    [
        warning,
        Some(describe_average(summary, overview.range, units)),
        describe_daily_rhythm(&overview.weekly_pattern, overview.range, units),
        condition,
        describe_outages(&overview.quality, &settings.timezone),
        describe_rejected(&overview.quality),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn describe_average(summary: &Summary, range: TimeRange, units: Units) -> String {
    let average = units.temperature(summary.temperature_c.avg);
    let period = range.label();
    match summary.temperature_c.change {
        None => format!("The temperature averaged {average}."),
        Some(change) if change.abs() < NOTICEABLE_TEMPERATURE_C => {
            format!("The temperature averaged {average}, about the same as the previous {period}.")
        }
        Some(change) => {
            let difference = units.temperature_difference(change.abs());
            let direction = if change > 0.0 { "warmer" } else { "cooler" };
            format!(
                "The temperature averaged {average}, {difference} {direction} than the previous {period}."
            )
        }
    }
}

fn describe_daily_rhythm(
    pattern: &[PatternCell],
    range: TimeRange,
    units: Units,
) -> Option<String> {
    if range == TimeRange::Day {
        return None;
    }
    let hours = average_by_hour(pattern);
    if hours.len() < 24 {
        return None;
    }
    let (coolest_hour, coolest) = hours.iter().copied().min_by(|a, b| a.1.total_cmp(&b.1))?;
    let (warmest_hour, warmest) = hours.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1))?;
    let swing = warmest - coolest;
    if swing < NOTICEABLE_TEMPERATURE_C {
        return Some("The temperature barely changes over a typical day.".to_owned());
    }
    Some(format!(
        "It is usually coolest around {} and warmest around {}, a swing of {}.",
        clock_hour(coolest_hour),
        clock_hour(warmest_hour),
        units.temperature_difference(swing),
    ))
}

fn average_by_hour(pattern: &[PatternCell]) -> Vec<(u32, f64)> {
    (0..24)
        .filter_map(|hour| {
            let days: Vec<f64> =
                pattern.iter().filter(|c| c.hour == hour).map(|c| c.temperature_c).collect();
            (!days.is_empty()).then(|| (hour, days.iter().sum::<f64>() / days.len() as f64))
        })
        .collect()
}

fn clock_hour(hour: u32) -> String {
    let suffix = if hour < 12 { "AM" } else { "PM" };
    let twelve_hour = if hour.is_multiple_of(12) { 12 } else { hour % 12 };
    format!("{twelve_hour} {suffix}")
}

fn describe_comfort(shares: &[ConditionShare]) -> Option<String> {
    let comfortable = shares.iter().find(|s| s.condition == Condition::Comfortable)?.share;
    let Some(problem) = main_discomfort(shares) else {
        return Some("Conditions stayed in the comfort range the whole time.".to_owned());
    };
    if comfortable == 0.0 {
        return Some(format!(
            "Conditions were never in the comfort range, mostly because it was {problem}."
        ));
    }
    Some(format!(
        "Conditions were in the comfort range {} of the time. The most common problem was air that was {problem}.",
        percent(comfortable),
    ))
}

pub(super) fn main_discomfort(shares: &[ConditionShare]) -> Option<&'static str> {
    shares
        .iter()
        .filter(|s| s.share > 0.0)
        .filter_map(|s| {
            let problem = match s.condition {
                Condition::Comfortable
                | Condition::Dry
                | Condition::Damp
                | Condition::FreezeRisk => return None,
                Condition::TooCold => "too cold",
                Condition::TooWarm => "too warm",
                Condition::TooDry => "too dry",
                Condition::TooHumid => "too humid",
            };
            Some((problem, s.share))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(problem, _)| problem)
}

/// Never rounds a partial share up to 100 % or down to 0 %.
pub(super) fn percent(share: f64) -> String {
    match share * 100.0 {
        p if p > 0.0 && p < 1.0 => "less than 1%".to_owned(),
        p if p > 99.0 && p < 100.0 => "more than 99%".to_owned(),
        p => format!("{p:.0}%"),
    }
}

fn describe_outages(quality: &DataQuality, timezone: &TimeZone) -> Option<String> {
    let longest = quality.gaps.iter().max_by_key(|gap| gap.duration())?;
    let began = local_moment(longest.from, timezone);
    let length = approximate_duration(longest.duration());
    Some(match quality.gaps.len() {
        1 => format!("No readings arrived for {length}, starting {began}."),
        count => format!(
            "Readings stopped {count} times. The longest gap was {length}, starting {began}."
        ),
    })
}

pub(super) fn local_moment(instant: Timestamp, timezone: &TimeZone) -> String {
    instant.to_zoned_datetime(timezone.clone()).strftime("%b %-d at %-I:%M %p").to_string()
}

pub(super) fn approximate_duration(duration: SignedDuration) -> String {
    let minutes = duration.as_mins();
    match minutes {
        ..=89 => format!("{minutes} minutes"),
        90..=2879 => format!("{:.0} hours", minutes as f64 / 60.0),
        _ => format!("{:.0} days", minutes as f64 / 1440.0),
    }
}

fn describe_rejected(quality: &DataQuality) -> Option<String> {
    match quality.rejected_readings {
        0 => None,
        1 => Some("1 stored reading was physically implausible and is left out.".to_owned()),
        n => Some(format!("{n} stored readings were physically implausible and are left out.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::analysis::{Gap, MetricSummary};

    fn chicago() -> TimeZone {
        TimeZone::get("America/Chicago").unwrap()
    }

    fn summary(avg: f64, change: Option<f64>) -> Summary {
        let at = "2026-12-01T00:00:00Z".parse().unwrap();
        let metric = MetricSummary { avg, min: avg, min_at: at, max: avg, max_at: at, change };
        Summary { temperature_c: metric, humidity: metric, pressure_hpa: None }
    }

    fn quality(gaps: Vec<Gap>) -> DataQuality {
        DataQuality {
            recording_since: None,
            readings: 1,
            expected_readings: 1,
            coverage: 1.0,
            rejected_readings: 0,
            gaps,
        }
    }

    #[test]
    fn compares_averages_in_the_chosen_units() {
        assert_eq!(
            describe_average(&summary(20.0, Some(-2.0)), TimeRange::Week, Units::Imperial),
            "The temperature averaged 68.0°F, 3.6°F cooler than the previous 7 days."
        );
        assert_eq!(
            describe_average(&summary(20.0, Some(2.0)), TimeRange::Year, Units::Metric),
            "The temperature averaged 20.0°C, 2.0°C warmer than the previous year."
        );
    }

    #[test]
    fn noise_is_not_reported_as_a_change() {
        let text = describe_average(&summary(20.0, Some(0.1)), TimeRange::Week, Units::Metric);
        assert!(text.ends_with("about the same as the previous 7 days."), "{text}");
    }

    #[test]
    fn finds_the_daily_rhythm() {
        let pattern: Vec<_> = (0..24)
            .map(|hour| PatternCell {
                weekday: 0,
                hour,
                temperature_c: match hour {
                    5 => 18.0,
                    16 => 23.0,
                    _ => 20.0,
                },
            })
            .collect();
        assert_eq!(
            describe_daily_rhythm(&pattern, TimeRange::Week, Units::Metric).unwrap(),
            "It is usually coolest around 5 AM and warmest around 4 PM, a swing of 5.0°C."
        );
        assert_eq!(describe_daily_rhythm(&pattern, TimeRange::Day, Units::Metric), None);
        assert_eq!(describe_daily_rhythm(&pattern[..20], TimeRange::Week, Units::Metric), None);
    }

    #[test]
    fn names_the_most_common_discomfort() {
        let shares = [
            ConditionShare { condition: Condition::Comfortable, share: 0.7 },
            ConditionShare { condition: Condition::TooCold, share: 0.1 },
            ConditionShare { condition: Condition::TooDry, share: 0.2 },
        ];
        let text = describe_comfort(&shares).unwrap();
        assert!(text.contains("70% of the time") && text.contains("too dry"), "{text}");

        let never = [
            ConditionShare { condition: Condition::Comfortable, share: 0.0 },
            ConditionShare { condition: Condition::TooCold, share: 1.0 },
        ];
        assert!(describe_comfort(&never).unwrap().contains("never in the comfort range"));
    }

    #[test]
    fn partial_shares_never_round_to_all_or_nothing() {
        assert_eq!(percent(0.998), "more than 99%");
        assert_eq!(percent(0.002), "less than 1%");
        assert_eq!(percent(1.0), "100%");
        assert_eq!(percent(0.0), "0%");
    }

    #[test]
    fn describes_the_longest_outage_in_local_time() {
        let from = "2026-12-03T20:00:00Z".parse().unwrap();
        let short = Gap { from, to: from + SignedDuration::from_mins(30) };
        let long = Gap { from, to: from + SignedDuration::from_hours(5) };
        assert_eq!(
            describe_outages(&quality(vec![short, long]), &chicago()).unwrap(),
            "Readings stopped 2 times. The longest gap was 5 hours, starting Dec 3 at 2:00 PM."
        );
        assert_eq!(describe_outages(&quality(vec![]), &chicago()), None);
    }

    #[test]
    fn clock_hours_read_naturally() {
        let names: Vec<_> = [0, 1, 12, 23].into_iter().map(clock_hour).collect();
        assert_eq!(names, ["12 AM", "1 AM", "12 PM", "11 PM"]);
    }
}
