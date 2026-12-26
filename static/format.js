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

/** Date formatters for one time zone and period. */
export function timeFormats(timeZone, range) {
  const format = (options) => {
    const formatter = new Intl.DateTimeFormat("en-US", { timeZone, ...options });
    return (time) => formatter.format(time);
  };
  const day = { month: "short", day: "numeric" };
  const clock = { hour: "numeric", minute: "2-digit" };
  return {
    tick: format(range === "24h" ? { hour: "numeric" } : range === "1y" ? { month: "short", year: "2-digit" } : day),
    point: format(range === "1y" ? { ...day, year: "numeric" } : { weekday: "short", ...day, ...clock }),
  };
}
