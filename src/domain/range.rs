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
    pub fn analysis_step(self) -> SignedDuration {
        match self {
            Self::Day => SignedDuration::from_mins(5),
            Self::Week => SignedDuration::from_mins(30),
            Self::Month | Self::Quarter | Self::Year => SignedDuration::from_hours(1),
        }
    }

    /// Bucket size used for drawing: a few hundred points, about one per horizontal pixel or two.
    pub fn display_step(self) -> SignedDuration {
        match self {
            Self::Day | Self::Week => self.analysis_step(),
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
    pub fn ending_at(now: Timestamp, range: TimeRange) -> Self {
        let from = floor_to(now - range.duration(), range.analysis_step());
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
        let window = Window::ending_at(at("2026-12-20T10:17:31.123456Z"), TimeRange::Week);
        assert_eq!(window.from, at("2026-12-13T10:00:00Z"));
        assert_eq!(window.previous_from, at("2026-12-06T10:00:00Z"));
        assert_eq!(window.to, at("2026-12-20T10:17:31.123Z"));
    }

    #[test]
    fn display_steps_are_multiples_of_analysis_steps() {
        for range in TimeRange::ALL {
            let remainder = range.display_step().as_secs() % range.analysis_step().as_secs();
            assert_eq!(remainder, 0, "{range:?}");
        }
    }

    #[test]
    fn every_range_draws_a_bounded_number_of_points() {
        for range in TimeRange::ALL {
            let points = range.duration().as_secs() / range.display_step().as_secs();
            assert!((200..=400).contains(&points), "{range:?} draws {points}");
        }
    }
}
