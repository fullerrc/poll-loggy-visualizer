use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

/// The fixed windows a visitor can ask for. Keeping the set closed bounds the cost of any request
/// and makes every answer cacheable, which matters on an endpoint open to the Internet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TimeRange {
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
    #[serde(rename = "90d")]
    Quarter,
    #[serde(rename = "1y")]
    Year,
}

/// Steps that line up with the hour, whatever the time zone's whole-hour offset.
const MINUTES_DIVIDING_AN_HOUR: [i64; 6] = [5, 10, 15, 20, 30, 60];

impl TimeRange {
    pub const ALL: [Self; 5] = [Self::Day, Self::Week, Self::Month, Self::Quarter, Self::Year];

    pub fn duration(self) -> SignedDuration {
        SignedDuration::from_hours(
            24 * match self {
                Self::Day => 1,
                Self::Week => 7,
                Self::Month => 30,
                Self::Quarter => 90,
                Self::Year => 365,
            },
        )
    }

    /// Bucket size used for analysis. Never coarser than an hour, so hour-of-day patterns survive.
    /// Otherwise wide enough for two readings, so a slightly late one leaves no empty bucket.
    pub fn analysis_step(self, poll_interval: SignedDuration) -> SignedDuration {
        let finest = match self {
            Self::Day => 5,
            Self::Week => 30,
            Self::Month | Self::Quarter | Self::Year => 60,
        };
        let minutes = MINUTES_DIVIDING_AN_HOUR
            .into_iter()
            .find(|&m| m >= finest && SignedDuration::from_mins(m) >= poll_interval * 2)
            .unwrap_or(60);
        SignedDuration::from_mins(minutes)
    }

    /// Bucket size used for drawing: a few hundred points, about one per horizontal pixel or two.
    pub fn display_step(self, poll_interval: SignedDuration) -> SignedDuration {
        match self {
            Self::Day | Self::Week => self.analysis_step(poll_interval),
            Self::Month => SignedDuration::from_hours(2),
            Self::Quarter => SignedDuration::from_hours(6),
            Self::Year => SignedDuration::from_hours(24),
        }
    }

    /// A phrase that reads correctly after "the previous".
    pub fn label(self) -> &'static str {
        match self {
            Self::Day => "24 hours",
            Self::Week => "7 days",
            Self::Month => "30 days",
            Self::Quarter => "90 days",
            Self::Year => "year",
        }
    }
}

/// The requested period and the equally long one before it, aligned to analysis buckets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub previous_from: Timestamp,
    pub from: Timestamp,
    pub to: Timestamp,
}

impl Window {
    pub fn ending_at(now: Timestamp, range: TimeRange, analysis_step: SignedDuration) -> Self {
        let from = floor_to(now - range.duration(), analysis_step);
        // MongoDB stores milliseconds, and browsers needn't parse anything finer.
        let to = floor_to(now, SignedDuration::from_millis(1));
        Self { previous_from: from - range.duration(), from, to }
    }
}

/// The last whole multiple of `step` (counted in UTC) at or before `instant`.
fn floor_to(instant: Timestamp, step: SignedDuration) -> Timestamp {
    let past_boundary = instant.as_nanosecond().rem_euclid(step.as_nanos());
    instant - SignedDuration::from_nanos_i128(past_boundary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn window_is_aligned_and_symmetrical() {
        let now = at("2026-12-20T10:17:31.123456Z");
        let window = Window::ending_at(now, TimeRange::Week, SignedDuration::from_mins(30));
        assert_eq!(window.from, at("2026-12-13T10:00:00Z"));
        assert_eq!(window.previous_from, at("2026-12-06T10:00:00Z"));
        assert_eq!(window.to, at("2026-12-20T10:17:31.123Z"));
    }

    #[test]
    fn display_steps_are_multiples_of_analysis_steps() {
        for (range, interval) in every_range_and_interval() {
            let analysis_step = range.analysis_step(interval).as_secs();
            let remainder = range.display_step(interval).as_secs() % analysis_step;
            assert_eq!(remainder, 0, "{range:?} every {interval:?}");
        }
    }

    #[test]
    fn every_range_draws_a_bounded_number_of_points() {
        for (range, interval) in every_range_and_interval() {
            let points = range.duration().as_secs() / range.display_step(interval).as_secs();
            assert!(points <= 400, "{range:?} every {interval:?} draws {points}");
        }
    }

    #[test]
    fn steps_hold_two_readings_of_a_slower_sensor() {
        let step = |range: TimeRange, minutes| {
            range.analysis_step(SignedDuration::from_mins(minutes)).as_mins()
        };
        assert_eq!(step(TimeRange::Day, 1), 5);
        assert_eq!(step(TimeRange::Day, 5), 10);
        assert_eq!(step(TimeRange::Week, 5), 30);
        assert_eq!(step(TimeRange::Month, 5), 60);
        assert_eq!(step(TimeRange::Day, 120), 60, "never coarser than an hour");
    }

    fn every_range_and_interval() -> impl Iterator<Item = (TimeRange, SignedDuration)> {
        TimeRange::ALL
            .into_iter()
            .flat_map(|range| [1, 5, 10, 30].map(|m| (range, SignedDuration::from_mins(m))))
    }
}
