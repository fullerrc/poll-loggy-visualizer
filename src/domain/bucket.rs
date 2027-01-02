use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Stat {
    pub avg: f64,
    pub min: f64,
    pub max: f64,
}

/// Aggregated readings for one slice of time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bucket {
    pub start: Timestamp,
    pub first_reading_at: Timestamp,
    pub last_reading_at: Timestamp,
    /// Number of plausible readings behind the statistics. Always at least one.
    pub readings: u64,
    pub temperature_c: Stat,
    pub humidity: Stat,
    /// Absent when the sensor has no barometer.
    pub pressure_hpa: Option<Stat>,
}

impl Bucket {
    /// Merges the bucket that follows this one.
    fn absorb(&mut self, other: &Bucket) {
        let weights = (self.readings as f64, other.readings as f64);
        self.temperature_c = combine(self.temperature_c, other.temperature_c, weights);
        self.humidity = combine(self.humidity, other.humidity, weights);
        self.pressure_hpa = match (self.pressure_hpa, other.pressure_hpa) {
            (Some(mine), Some(theirs)) => Some(combine(mine, theirs, weights)),
            (mine, theirs) => mine.or(theirs),
        };
        self.readings += other.readings;
        self.last_reading_at = other.last_reading_at;
    }
}

fn combine(a: Stat, b: Stat, (weight_a, weight_b): (f64, f64)) -> Stat {
    Stat {
        avg: (a.avg * weight_a + b.avg * weight_b) / (weight_a + weight_b),
        min: a.min.min(b.min),
        max: a.max.max(b.max),
    }
}

/// Merges chronologically ordered buckets into coarser ones that start on local wall-clock
/// boundaries, so a daily bucket is the household's day and not the UTC day.
pub fn roll_up(buckets: &[Bucket], step: SignedDuration, timezone: &TimeZone) -> Vec<Bucket> {
    let mut merged: Vec<Bucket> = Vec::new();
    for bucket in buckets {
        let start = local_floor(bucket.start, step, timezone);
        match merged.last_mut() {
            Some(last) if last.start == start => last.absorb(bucket),
            _ => merged.push(Bucket { start, ..*bucket }),
        }
    }
    merged
}

fn local_floor(instant: Timestamp, step: SignedDuration, timezone: &TimeZone) -> Timestamp {
    let offset = timezone.to_offset(instant).seconds();
    let local_seconds = instant.as_second() + i64::from(offset);
    let past_boundary = local_seconds.rem_euclid(step.as_secs());
    Timestamp::from_second(instant.as_second() - past_boundary).unwrap_or(instant)
}

#[cfg(test)]
pub mod test_support {
    use super::*;

    pub fn steady(value: f64) -> Stat {
        Stat { avg: value, min: value, max: value }
    }

    pub fn bucket(start: Timestamp, temperature_c: f64, humidity: f64) -> Bucket {
        Bucket {
            start,
            first_reading_at: start,
            last_reading_at: start + SignedDuration::from_mins(59),
            readings: 60,
            temperature_c: steady(temperature_c),
            humidity: steady(humidity),
            pressure_hpa: Some(steady(1013.0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn chicago() -> TimeZone {
        TimeZone::get("America/Chicago").unwrap()
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn averages_are_weighted_by_reading_count() {
        let start = at("2026-12-01T06:00:00Z");
        let sparse = Bucket { readings: 1, ..bucket(start, 30.0, 40.0) };
        let dense =
            Bucket { readings: 3, ..bucket(start + SignedDuration::from_hours(1), 10.0, 40.0) };

        let merged = roll_up(&[sparse, dense], SignedDuration::from_hours(24), &chicago());

        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].readings, 4);
        assert_eq!(merged[0].temperature_c, Stat { avg: 15.0, min: 10.0, max: 30.0 });
    }

    #[test]
    fn daily_buckets_start_at_local_midnight() {
        let before_midnight = bucket(at("2026-12-02T05:00:00Z"), 20.0, 40.0);
        let after_midnight = bucket(at("2026-12-02T06:00:00Z"), 20.0, 40.0);

        let merged =
            roll_up(&[before_midnight, after_midnight], SignedDuration::from_hours(24), &chicago());

        let starts: Vec<_> = merged.iter().map(|b| b.start).collect();
        assert_eq!(starts, [at("2026-12-01T06:00:00Z"), at("2026-12-02T06:00:00Z")]);
    }

    #[test]
    fn rolling_up_across_a_dst_change_loses_nothing() {
        // US clocks fall back at 2026-11-01T07:00Z.
        let hours: Vec<_> = (0..72)
            .map(|h| bucket(at("2026-10-31T05:00:00Z") + SignedDuration::from_hours(h), 20.0, 40.0))
            .collect();

        let merged = roll_up(&hours, SignedDuration::from_hours(6), &chicago());

        assert_eq!(merged.iter().map(|b| b.readings).sum::<u64>(), 72 * 60);
        assert!(merged.windows(2).all(|pair| pair[0].start < pair[1].start));
    }
}
