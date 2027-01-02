//! Turns time buckets into the overview the dashboard shows.

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

use super::bucket::{Bucket, Stat, roll_up};
use super::climate::{Comfort, ComfortBounds, dew_point_c};
use super::range::{TimeRange, Window};

/// One missed poll is a hiccup; this many intervals without a reading is an outage.
const LATE_AFTER_INTERVALS: i32 = 3;

/// What the store returns for a window, both periods included.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct History {
    /// Chronological. Slices without a plausible reading are absent.
    pub buckets: Vec<Bucket>,
    /// Implausible readings since the start of the requested period.
    pub rejected_readings: u64,
}

#[derive(Debug, Clone)]
pub struct AnalysisSettings {
    pub timezone: TimeZone,
    pub comfort: ComfortBounds,
}

#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub range: TimeRange,
    pub from: Timestamp,
    pub to: Timestamp,
    pub timezone: String,
    pub step_seconds: i64,
    pub series: Vec<SeriesPoint>,
    /// Absent when the period holds no readings at all.
    pub summary: Option<Summary>,
    pub comfort: Vec<ComfortShare>,
    pub weekly_pattern: Vec<PatternCell>,
    pub quality: DataQuality,
    /// For comparing sensors over the hours they share.
    #[serde(skip)]
    pub hourly: Vec<Bucket>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct SeriesPoint {
    pub start: Timestamp,
    pub temperature_c: Stat,
    pub humidity: Stat,
    pub pressure_hpa: Option<Stat>,
    pub dew_point_c: f64,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Summary {
    pub temperature_c: MetricSummary,
    pub humidity: MetricSummary,
    pub pressure_hpa: Option<MetricSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct MetricSummary {
    pub avg: f64,
    pub min: f64,
    pub min_at: Timestamp,
    pub max: f64,
    pub max_at: Timestamp,
    /// Difference between this period's average and the previous one's, when there was one.
    pub change: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ComfortShare {
    pub comfort: Comfort,
    /// Fraction of readings, 0 to 1.
    pub share: f64,
}

/// Average temperature for one hour of the week, in local time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PatternCell {
    /// 0 is Monday.
    pub weekday: u32,
    pub hour: u32,
    pub temperature_c: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DataQuality {
    /// When the sensor started, if that was during the period.
    pub recording_since: Option<Timestamp>,
    pub readings: u64,
    pub expected_readings: u64,
    /// Fraction of expected readings that arrived, 0 to 1.
    pub coverage: f64,
    pub rejected_readings: u64,
    pub gaps: Vec<Gap>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Gap {
    pub from: Timestamp,
    pub to: Timestamp,
}

impl Gap {
    pub fn duration(&self) -> SignedDuration {
        self.to.duration_since(self.from)
    }
}

pub fn analyze(
    history: &History,
    range: TimeRange,
    window: Window,
    poll_interval: SignedDuration,
    settings: &AnalysisSettings,
) -> Overview {
    let split = history.buckets.partition_point(|b| b.start < window.from);
    let (previous, current) = history.buckets.split_at(split);
    Overview {
        range,
        from: window.from,
        to: window.to,
        timezone: settings.timezone.iana_name().unwrap_or("UTC").to_owned(),
        step_seconds: range.display_step(poll_interval).as_secs(),
        series: series(current, range.display_step(poll_interval), &settings.timezone),
        summary: summarize(current, previous),
        comfort: comfort_shares(current, &settings.comfort),
        weekly_pattern: weekly_pattern(current, &settings.timezone),
        quality: DataQuality::assess(
            history,
            current,
            !previous.is_empty(),
            range.analysis_step(poll_interval),
            window,
            poll_interval,
        ),
        hourly: roll_up(current, SignedDuration::from_hours(1), &settings.timezone),
    }
}

fn series(buckets: &[Bucket], step: SignedDuration, timezone: &TimeZone) -> Vec<SeriesPoint> {
    roll_up(buckets, step, timezone)
        .into_iter()
        .map(|bucket| SeriesPoint {
            start: bucket.start,
            temperature_c: bucket.temperature_c,
            humidity: bucket.humidity,
            pressure_hpa: bucket.pressure_hpa,
            dew_point_c: dew_point_c(bucket.temperature_c.avg, bucket.humidity.avg),
        })
        .collect()
}

fn summarize(current: &[Bucket], previous: &[Bucket]) -> Option<Summary> {
    let previous = if is_comparable(previous, current) { previous } else { &[] };
    Some(Summary {
        temperature_c: summarize_metric(current, previous, |b| Some(b.temperature_c))?,
        humidity: summarize_metric(current, previous, |b| Some(b.humidity))?,
        pressure_hpa: summarize_metric(current, previous, |b| b.pressure_hpa),
    })
}

/// A previous period that was mostly unrecorded says little about how things have changed.
fn is_comparable(previous: &[Bucket], current: &[Bucket]) -> bool {
    count_readings(previous) * 2 >= count_readings(current)
}

fn count_readings(buckets: &[Bucket]) -> u64 {
    buckets.iter().map(|b| b.readings).sum()
}

fn summarize_metric(
    current: &[Bucket],
    previous: &[Bucket],
    metric: impl Fn(&Bucket) -> Option<Stat>,
) -> Option<MetricSummary> {
    let avg = weighted_average(current, &metric)?;
    let measured = || current.iter().filter_map(|b| Some((b.start, metric(b)?)));
    let (min_at, lowest) = measured().min_by(|a, b| a.1.min.total_cmp(&b.1.min))?;
    let (max_at, highest) = measured().max_by(|a, b| a.1.max.total_cmp(&b.1.max))?;
    Some(MetricSummary {
        avg,
        min: lowest.min,
        min_at,
        max: highest.max,
        max_at,
        change: weighted_average(previous, &metric).map(|before| avg - before),
    })
}

pub(super) fn weighted_average<'a>(
    buckets: impl IntoIterator<Item = &'a Bucket>,
    metric: impl Fn(&Bucket) -> Option<Stat>,
) -> Option<f64> {
    let (total, readings) = buckets
        .into_iter()
        .filter_map(|b| Some((metric(b)?.avg, b.readings as f64)))
        .fold((0.0, 0.0), |(total, count), (avg, n)| (total + avg * n, count + n));
    (readings > 0.0).then_some(total / readings)
}

fn comfort_shares(buckets: &[Bucket], bounds: &ComfortBounds) -> Vec<ComfortShare> {
    let total = count_readings(buckets);
    if total == 0 {
        return Vec::new();
    }
    Comfort::ALL
        .into_iter()
        .map(|comfort| {
            let matching: u64 = buckets
                .iter()
                .filter(|b| bounds.classify(b.temperature_c.avg, b.humidity.avg) == comfort)
                .map(|b| b.readings)
                .sum();
            ComfortShare { comfort, share: matching as f64 / total as f64 }
        })
        .collect()
}

fn weekly_pattern(buckets: &[Bucket], timezone: &TimeZone) -> Vec<PatternCell> {
    let mut cells = [[(0.0, 0_u64); 24]; 7];
    for bucket in buckets {
        let local = bucket.start.to_zoned_datetime(timezone.clone());
        let weekday = local.weekday().to_monday_zero_offset() as usize;
        let (total, readings) = &mut cells[weekday][local.hour() as usize];
        *total += bucket.temperature_c.avg * bucket.readings as f64;
        *readings += bucket.readings;
    }
    (0..7_u32)
        .flat_map(|weekday| (0..24_u32).map(move |hour| (weekday, hour)))
        .filter_map(|(weekday, hour)| {
            let (total, readings) = cells[weekday as usize][hour as usize];
            (readings > 0).then_some(PatternCell {
                weekday,
                hour,
                temperature_c: total / readings as f64,
            })
        })
        .collect()
}

impl DataQuality {
    fn assess(
        history: &History,
        current: &[Bucket],
        was_recording_before: bool,
        step: SignedDuration,
        window: Window,
        poll_interval: SignedDuration,
    ) -> Self {
        let recording_since = if was_recording_before {
            window.from
        } else {
            // A logger installed mid-period isn't missing the time before it existed.
            current.first().map_or(window.to, |first| first.first_reading_at)
        };
        let readings = count_readings(current);
        let elapsed = window.to.duration_since(recording_since).as_millis();
        let interval = poll_interval.as_millis().max(1);
        let expected_readings = u64::try_from(elapsed / interval).unwrap_or(0);
        let started_at = current.first().map(|first| first.first_reading_at);
        Self {
            recording_since: started_at.filter(|_| !was_recording_before),
            readings,
            expected_readings,
            coverage: if expected_readings == 0 {
                0.0
            } else {
                (readings as f64 / expected_readings as f64).min(1.0)
            },
            rejected_readings: history.rejected_readings,
            gaps: find_gaps(
                current,
                step.max(poll_interval * LATE_AFTER_INTERVALS),
                recording_since,
                window.to,
            ),
        }
    }
}

/// Silences longer than `tolerance`, which is at least one analysis step, timed from the readings around them. Shorter ones can
/// hide inside a bucket, so they are only visible as reduced coverage.
fn find_gaps(
    buckets: &[Bucket],
    tolerance: SignedDuration,
    recording_since: Timestamp,
    to: Timestamp,
) -> Vec<Gap> {
    let resumed = buckets.iter().map(|b| b.first_reading_at).chain([to]);
    let stopped = [recording_since].into_iter().chain(buckets.iter().map(|b| b.last_reading_at));
    stopped
        .zip(resumed)
        .map(|(from, to)| Gap { from, to })
        .filter(|gap| gap.duration() > tolerance)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::bucket::test_support::bucket;
    use super::*;

    fn settings() -> AnalysisSettings {
        AnalysisSettings {
            timezone: TimeZone::get("America/Chicago").unwrap(),
            comfort: ComfortBounds::default(),
        }
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn now() -> Timestamp {
        at("2026-12-20T12:00:00Z")
    }

    fn analyze_month(buckets: Vec<Bucket>) -> Overview {
        let history = History { buckets, rejected_readings: 0 };
        analyze(&history, TimeRange::Month, month(), SignedDuration::from_mins(1), &settings())
    }

    fn month() -> Window {
        Window::ending_at(now(), TimeRange::Month, SignedDuration::from_hours(1))
    }

    fn hourly(from: Timestamp, hours: i64, temperature_c: f64) -> Vec<Bucket> {
        (0..hours)
            .map(|h| bucket(from + SignedDuration::from_hours(h), temperature_c, 45.0))
            .collect()
    }

    #[test]
    fn empty_history_yields_an_empty_overview() {
        let overview = analyze_month(Vec::new());
        assert!(overview.summary.is_none());
        assert!(overview.series.is_empty());
        assert!(overview.comfort.is_empty());
        assert!(overview.quality.gaps.is_empty());
        assert_eq!(overview.quality.coverage, 0.0);
    }

    #[test]
    fn compares_with_the_previous_period() {
        let window = month();
        let mut buckets = hourly(window.from - SignedDuration::from_hours(10), 10, 18.0);
        buckets.extend(hourly(window.from, 10, 21.0));

        let summary = analyze_month(buckets).summary.unwrap();

        assert_eq!(summary.temperature_c.avg, 21.0);
        assert_eq!(summary.temperature_c.change, Some(3.0));
    }

    #[test]
    fn has_no_comparison_without_a_previous_period() {
        let overview = analyze_month(hourly(now() - SignedDuration::from_hours(5), 5, 21.0));
        assert_eq!(overview.summary.unwrap().temperature_c.change, None);
    }

    #[test]
    fn a_mostly_unrecorded_previous_period_is_not_compared() {
        let window = month();
        let mut buckets = hourly(window.from - SignedDuration::from_hours(4), 4, 18.0);
        buckets.extend(hourly(window.from, 10, 21.0));
        assert_eq!(analyze_month(buckets).summary.unwrap().temperature_c.change, None);
    }

    #[test]
    fn extremes_carry_their_time() {
        let start = now() - SignedDuration::from_hours(3);
        let mut buckets = hourly(start, 3, 21.0);
        buckets[0].temperature_c.min = 12.0;
        buckets[2].temperature_c.max = 30.0;

        let temperature = analyze_month(buckets).summary.unwrap().temperature_c;

        assert_eq!((temperature.min, temperature.min_at), (12.0, start));
        assert_eq!(
            (temperature.max, temperature.max_at),
            (30.0, start + SignedDuration::from_hours(2))
        );
    }

    #[test]
    fn comfort_shares_add_up_to_one() {
        let start = now() - SignedDuration::from_hours(4);
        let mut buckets = hourly(start, 3, 22.0);
        buckets.push(bucket(start + SignedDuration::from_hours(3), 10.0, 45.0));

        let shares = analyze_month(buckets).comfort;

        assert_eq!(shares.iter().map(|s| s.share).sum::<f64>(), 1.0);
        assert_eq!(shares[0], ComfortShare { comfort: Comfort::Comfortable, share: 0.75 });
        assert_eq!(shares[1], ComfortShare { comfort: Comfort::TooCold, share: 0.25 });
    }

    #[test]
    fn weekly_pattern_uses_local_time() {
        // 03:00 UTC on Monday is still Sunday evening in Chicago.
        let overview = analyze_month(vec![bucket(at("2026-12-14T03:00:00Z"), 21.0, 45.0)]);
        assert_eq!(
            overview.weekly_pattern,
            [PatternCell { weekday: 6, hour: 21, temperature_c: 21.0 }]
        );
    }

    #[test]
    fn full_recording_has_full_coverage_and_no_gaps() {
        let quality =
            analyze_month(hourly(now() - SignedDuration::from_hours(48), 48, 21.0)).quality;
        assert_eq!(quality.coverage, 1.0);
        assert!(quality.gaps.is_empty());
    }

    #[test]
    fn reports_outages_inside_and_at_the_end_of_the_period() {
        let start = now() - SignedDuration::from_hours(10);
        let mut buckets = hourly(start, 2, 21.0);
        buckets.extend(hourly(start + SignedDuration::from_hours(5), 2, 21.0));

        let quality = analyze_month(buckets).quality;

        assert_eq!(
            quality.gaps,
            [
                Gap {
                    from: start + SignedDuration::from_mins(60 + 59),
                    to: start + SignedDuration::from_hours(5),
                },
                Gap { from: start + SignedDuration::from_mins(6 * 60 + 59), to: now() },
            ]
        );
        assert_eq!(quality.coverage, 0.4);
    }

    #[test]
    fn a_slow_sensor_reporting_on_schedule_has_full_coverage_and_no_gaps() {
        let interval = SignedDuration::from_mins(5);
        let step = TimeRange::Day.analysis_step(interval);
        let window = Window::ending_at(now(), TimeRange::Day, step);
        // Two readings per bucket, each interval a little longer than configured.
        let buckets = (0..143)
            .map(|n| {
                let start = window.from + step * n;
                Bucket {
                    first_reading_at: start + SignedDuration::from_secs(20),
                    last_reading_at: start + SignedDuration::from_secs(320),
                    readings: 2,
                    pressure_hpa: None,
                    ..bucket(start, 21.0, 45.0)
                }
            })
            .collect();
        let history = History { buckets, rejected_readings: 0 };

        let overview = analyze(&history, TimeRange::Day, window, interval, &settings());

        assert_eq!(overview.quality.gaps, []);
        assert!(overview.quality.coverage > 0.99, "{}", overview.quality.coverage);
        assert_eq!(overview.step_seconds, 600);
        assert!(overview.summary.unwrap().pressure_hpa.is_none());
    }

    #[test]
    fn says_when_a_sensor_started_during_the_period() {
        let start = now() - SignedDuration::from_hours(5);
        assert_eq!(analyze_month(hourly(start, 5, 21.0)).quality.recording_since, Some(start));

        let long_running = hourly(month().from - SignedDuration::from_hours(5), 10, 21.0);
        assert_eq!(analyze_month(long_running).quality.recording_since, None);
    }

    #[test]
    fn silence_since_the_previous_period_counts_as_a_gap() {
        let window = month();
        let quality =
            analyze_month(hourly(window.from - SignedDuration::from_hours(2), 1, 21.0)).quality;
        assert_eq!(quality.gaps, [Gap { from: window.from, to: now() }]);
    }
}
