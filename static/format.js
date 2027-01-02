// Pure helpers: units, number and date formatting, and scale arithmetic.

export function temperatureIn(units, celsius) {
  return units === "metric" ? celsius : celsius * 1.8 + 32;
}

export function temperatureSymbol(units) {
  return units === "metric" ? "°C" : "°F";
}

/** Round axis ticks covering [low, high], at least two of them. */
export function niceTicks(low, high, target = 4) {
  const span = high - low || 1;
  const magnitude = 10 ** Math.floor(Math.log10(span / target));
  const step = [1, 2, 5, 10].map((m) => m * magnitude).find((s) => span / s <= target);
  const first = Math.floor(low / step);
  const last = Math.max(Math.ceil(high / step), first + 1);
  return Array.from({ length: last - first + 1 }, (_, i) => Number(((first + i) * step).toFixed(6)));
}

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
/** Shorter spans are labeled with hours, longer ones with dates. */
const LONGEST_HOURLY_SPAN = 2 * DAY;
const TICK_HOURS = [1, 2, 3, 4, 6, 12, 24, 48, 96, 168, 336, 720, 1440];

/** At most `count` or so axis positions on round local hours or midnights. `offsetAt(time)` is the zone's UTC offset. */
export function timeTicks(from, to, count, offsetAt) {
  const shortest = to - from < LONGEST_HOURLY_SPAN ? HOUR : DAY;
  const step = (TICK_HOURS.find((hours) => hours * HOUR >= shortest && (to - from) / (hours * HOUR) <= count) ?? TICK_HOURS.at(-1)) * HOUR;
  const ticks = [];
  for (let local = Math.ceil((from + offsetAt(from)) / step) * step; ; local += step) {
    // The offset differs on either side of a daylight saving change.
    const time = local - offsetAt(local - offsetAt(from));
    if (time > to) return ticks;
    if (time >= from) ticks.push(time);
  }
}

/** Splits points wherever readings are missing, so a line never bridges an outage. */
export function splitAtGaps(points, stepSeconds) {
  const segments = [];
  let previous = -Infinity;
  for (const point of points) {
    if (point.time - previous > stepSeconds * 1000 * 1.5) segments.push([]);
    segments.at(-1).push(point);
    previous = point.time;
  }
  return segments;
}

/** Index of the point closest in time. `points` is sorted and not empty. */
export function nearestIndex(points, time) {
  let low = 0;
  let high = points.length - 1;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (points[middle].time < time) low = middle + 1;
    else high = middle;
  }
  const isPreviousCloser = low > 0 && time - points[low - 1].time < points[low].time - time;
  return isPreviousCloser ? low - 1 : low;
}

/** The point whose step covers or adjoins `time`, or undefined where readings are missing. */
export function pointAt(points, time, stepSeconds) {
  if (points.length === 0) return undefined;
  const point = points[nearestIndex(points, time)];
  return Math.abs(point.time - time) <= stepSeconds * 500 ? point : undefined;
}

/** Moves positions apart until they are at least `gap` from each other, keeping their order and staying in bounds. */
export function spreadOut(positions, gap, low, high) {
  const order = positions.map((_, index) => index).sort((a, b) => positions[a] - positions[b]);
  const placed = [...positions];
  let limit = low;
  for (const index of order) {
    placed[index] = Math.max(placed[index], limit);
    limit = placed[index] + gap;
  }
  limit = high;
  for (const index of order.reverse()) {
    placed[index] = Math.min(placed[index], limit);
    limit = placed[index] - gap;
  }
  return placed;
}

/** Partial shares never round to 0% or 100%. */
export function percent(share) {
  const value = share * 100;
  if (value > 0 && value < 1) return "<1%";
  if (value > 99 && value < 100) return ">99%";
  return `${Math.round(value)}%`;
}

export function relativeAge(milliseconds) {
  const minutes = Math.floor(milliseconds / 60000);
  if (minutes < 1) return "less than a minute ago";
  if (minutes < 60) return `${minutes} min ago`;
  if (minutes < 48 * 60) return `${Math.floor(minutes / 60)} h ago`;
  return `${Math.floor(minutes / 1440)} days ago`;
}

export function dewPointFeel(celsius) {
  if (celsius < 5) return "Dry air";
  if (celsius < 16) return "Pleasant";
  if (celsius < 20) return "Slightly muggy";
  return "Muggy";
}

/** Date formatters for one time zone and period. Axis labels suit the time span actually drawn. */
export function timeFormats(timeZone, range, spanMs) {
  const format = (options) => {
    const formatter = new Intl.DateTimeFormat("en-US", { timeZone, ...options });
    return (time) => formatter.format(time);
  };
  const day = { month: "short", day: "numeric" };
  const clock = { hour: "numeric", minute: "2-digit" };
  const wallClock = new Intl.DateTimeFormat("en-US", {
    timeZone, hourCycle: "h23", year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric",
  });
  const offset = (time) => {
    const minute = Math.floor(time / 60_000) * 60_000;
    const part = Object.fromEntries(wallClock.formatToParts(minute).map(({ type, value }) => [type, Number(value)]));
    return Date.UTC(part.year, part.month - 1, part.day, part.hour, part.minute) - minute;
  };
  return {
    offset,
    tick: format(spanMs < LONGEST_HOURLY_SPAN ? { hour: "numeric" } : spanMs > 300 * DAY ? { month: "short", year: "2-digit" } : day),
    point: format(range === "1y" ? { ...day, year: "numeric" } : { weekday: "short", ...day, ...clock }),
  };
}
