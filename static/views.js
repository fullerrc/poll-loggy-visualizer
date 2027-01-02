// Puts loaded data on the page: the sensor cards, one sensor in detail, or all of them compared.

import { drawLines, drawPattern, drawShares, element } from "./charts.js";
import { dewPointFeel, percent, pointAt, relativeAge, temperatureIn, temperatureSymbol, timeFormats } from "./format.js";

const PRESSURE_TRENDS = {
  falling_fast: "Falling fast: a storm may be near",
  falling: "Falling: less settled weather",
  steady: "Steady",
  rising: "Rising: weather improving",
  rising_fast: "Rising fast: often windy, then clear",
};
const CONDITION_NAMES = {
  comfortable: "Comfortable",
  too_cold: "Too cold",
  too_warm: "Too warm",
  too_dry: "Too dry",
  too_humid: "Too humid",
  dry: "Dry",
  damp: "Damp",
  freeze_risk: "Freeze risk",
};
/** Unlike discomfort, these can damage the house. */
const HARMFUL_CONDITIONS = ["damp", "freeze_risk"];

const describeCondition = (condition) => `${HARMFUL_CONDITIONS.includes(condition) ? "⚠ " : ""}${CONDITION_NAMES[condition]}`;
const SERIES_COLORS = 8;

const byId = (id) => document.getElementById(id);

/** Colors belong to a sensor's place in the full list, so they are the same in every view. */
const sensorColor = (index) => (index < SERIES_COLORS ? `var(--series-${index + 1})` : "var(--series-other)");

const formatTemperature = (units, celsius) => `${temperatureIn(units, celsius).toFixed(1)}${temperatureSymbol(units)}`;

function swatch(color) {
  const mark = element("i", undefined, "swatch");
  mark.style.background = color;
  return mark;
}

// Sensor cards

export function showCards(sensors, selected, units) {
  const container = byId("sensors");
  container.hidden = sensors.length < 2;
  const ids = ["", ...sensors.map(({ id }) => id)];
  let inputs = [...container.querySelectorAll("input")];
  // Existing cards are updated in place so that keyboard focus survives a refresh.
  if (inputs.map((input) => input.value).join("\n") !== ids.join("\n")) {
    container.querySelectorAll("label").forEach((card) => card.remove());
    container.append(...ids.map(emptyCard));
    inputs = [...container.querySelectorAll("input")];
  }
  const contents = [allSensorsCard(sensors, units), ...sensors.map((sensor, index) => sensorCard(sensor, index, units))];
  inputs.forEach((input, index) => {
    input.checked = input.value === selected;
    input.nextElementSibling.replaceChildren(...contents[index]);
  });
}

function emptyCard(id) {
  const card = element("label", undefined, "card");
  const input = element("input");
  input.type = "radio";
  input.name = "sensor";
  input.value = id;
  card.append(input, element("span"));
  return card;
}

function cardLines(title, value, detail, state) {
  return [title, element("strong", value), element("small", detail), element("small", state)];
}

function allSensorsCard(sensors, units) {
  const live = sensors.flatMap(({ current }) => (current && !current.stale ? [current.temperature_c] : []));
  const [low, high] = [Math.min(...live), Math.max(...live)].map((celsius) => temperatureIn(units, celsius).toFixed(0));
  const span = low === high ? low : `${low} to ${high}`;
  const silent = sensors.length - live.length;
  const harmful = sensors.filter(({ current }) => current && !current.stale && HARMFUL_CONDITIONS.includes(current.condition)).length;
  return cardLines(
    element("b", "All sensors"),
    live.length ? `${span}${temperatureSymbol(units)}` : "–",
    `${sensors.length} sensors`,
    silent ? `⚠ ${silent} not reporting` : harmful ? `⚠ ${harmful} need${harmful === 1 ? "s" : ""} attention` : "All reporting",
  );
}

function sensorCard({ name, current }, index, units) {
  const title = element("b");
  title.append(swatch(sensorColor(index)), element("span", name));
  if (!current) return cardLines(title, "–", "No readings yet", "");
  return cardLines(
    title,
    formatTemperature(units, current.temperature_c),
    `${current.humidity.toFixed(0)}% humidity`,
    current.stale ? `⚠ Last seen ${relativeAge(Date.now() - Date.parse(current.recorded_at))}` : describeCondition(current.condition),
  );
}

// Shared parts

export function showNothing() {
  byId("current").hidden = true;
  showEmpty("No readings yet. Charts appear once poll-loggy has stored some.");
}

function showEmpty(message) {
  byId("empty").textContent = message;
  byId("empty").hidden = false;
  byId("overview").hidden = true;
}

function showSections({ isComparison }) {
  byId("empty").hidden = true;
  byId("overview").hidden = false;
  byId("legend").hidden = !isComparison;
  byId("by-sensor").hidden = !isComparison;
  byId("details").hidden = isComparison;
}

function metricsIn(units) {
  const inUnits = (stat) => ({
    avg: temperatureIn(units, stat.avg),
    min: temperatureIn(units, stat.min),
    max: temperatureIn(units, stat.max),
  });
  return [
    { name: "Temperature", unit: temperatureSymbol(units), digits: 1, stat: (point) => inUnits(point.temperature_c) },
    { name: "Humidity", unit: "%", digits: 0, stat: (point) => point.humidity },
    { name: "Pressure", unit: " hPa", digits: 1, stat: (point) => point.pressure_hpa },
  ];
}

const withTimes = (series) => series.map((point) => ({ ...point, time: Date.parse(point.start) }));

/** What one sensor contributes to one chart. */
function chartSeries(metric, { name, color, points, stepSeconds }) {
  return {
    name,
    color,
    stepSeconds,
    points: points.filter(metric.stat).map((point) => ({ time: point.time, ...metric.stat(point) })),
  };
}

/** Skips the time before the first sensor existed. The first bucket can start slightly before the period does. */
function timeSpan(overviews) {
  const starts = overviews.flatMap(({ from, series, quality }) => [
    quality.recording_since ?? from,
    ...series.slice(0, 1).map((point) => point.start),
  ]);
  return {
    from: Math.min(...starts.map(Date.parse)),
    to: Math.max(...overviews.map(({ to }) => Date.parse(to))),
  };
}

function fillTable(table, headings, rows) {
  const head = element("thead");
  const headingRow = element("tr");
  headingRow.append(...headings.map((text) => {
    const cell = element("th", text);
    cell.scope = "col";
    return cell;
  }));
  head.append(headingRow);
  const body = element("tbody");
  body.append(...rows.map((cells) => {
    const row = element("tr");
    row.append(...cells.map((content) => {
      const cell = element("td");
      cell.append(content);
      return cell;
    }));
    return row;
  }));
  table.replaceChildren(head, body);
}

// One sensor

export function showSensor(sensor, index, overview, units) {
  const color = sensorColor(index);
  byId("overview").style.setProperty("--sensor", color);
  showCurrent(sensor, color, units);
  if (!overview.summary) {
    showEmpty(`${sensor.name} has no readings in this period. Try a longer one.`);
    return;
  }
  showSections({ isComparison: false });

  const points = withTimes(overview.series);
  const span = timeSpan([overview]);
  const formats = timeFormats(overview.timezone, overview.range, span.to - span.from);
  const metrics = metricsIn(units).filter(({ stat }) => points.some(stat));
  const source = { name: sensor.name, color, points, stepSeconds: overview.step_seconds };

  byId("insights").replaceChildren(...overview.insights.map((text) => element("li", text)));
  const { recording_since } = overview.quality;
  byId("series-note").textContent =
    "Lines show averages. The shaded bands run from the lowest to the highest reading." +
    (recording_since ? ` This sensor's first reading was on ${dayIn(overview.timezone, recording_since)}.` : "");
  drawLines(byId("series-charts"), {
    panels: metrics.map((metric) => ({ ...metric, series: [chartSeries(metric, source)] })),
    formats,
    ...span,
  });
  showPattern(overview, units, color);
  showConditions(overview, units);
  fillTable(
    byId("table"),
    ["Starting", ...metrics.flatMap(({ name, unit }) => [`${name}, ${unit.trim()}`, "Low to high"]), `Dew point, ${temperatureSymbol(units)}`],
    points.map((point) => [
      formats.point(point.time),
      ...metrics.flatMap(({ stat, digits }) => averageAndRange(stat(point), digits)),
      temperatureIn(units, point.dew_point_c).toFixed(1),
    ]),
  );
  const { readings, expected_readings, coverage } = overview.quality;
  byId("quality").textContent =
    `${readings.toLocaleString("en-US")} of about ${expected_readings.toLocaleString("en-US")} expected readings (${percent(coverage)}).`;
}

function showConditions({ placement, conditions, crawlspace_limits: limits }, units) {
  const isCrawlspace = placement === "crawlspace";
  byId("conditions-title").textContent = isCrawlspace ? "Damp and frost" : "Comfort";
  byId("conditions-note").textContent = "Share of the period spent in each condition." + (isCrawlspace
    ? ` Damp is above ${limits.max_humidity}% humidity, where mold can grow. Freeze risk is below ${formatTemperature(units, limits.min_temperature_c)}.`
    : "");
  drawShares(byId("conditions-chart"), conditions.map(({ condition, share }) => ({ name: CONDITION_NAMES[condition], share })));
}

function averageAndRange(stat, digits) {
  if (!stat) return ["–", "–"];
  return [stat.avg.toFixed(digits), `${stat.min.toFixed(digits)} to ${stat.max.toFixed(digits)}`];
}

function showCurrent({ id, name, placement, current }, color, units) {
  byId("current").hidden = !current;
  if (!current) return;
  const title = byId("current-title");
  title.replaceChildren(swatch(color), element("span", name));
  if (name !== id) title.append(element("small", id, "note"));
  byId("now-temperature").textContent = formatTemperature(units, current.temperature_c);
  const age = relativeAge(Date.now() - Date.parse(current.recorded_at));
  byId("now-condition").textContent = current.stale ? `⚠ Last reading ${age}` : `${describeCondition(current.condition)} · ${age}`;
  byId("now-humidity").textContent = `${current.humidity.toFixed(0)}%`;
  byId("now-dew-point").textContent = formatTemperature(units, current.dew_point_c);
  byId("now-dew-note").textContent =
    placement === "crawlspace" ? "Water condenses on anything colder" : dewPointFeel(current.dew_point_c);
  const hasPressure = current.pressure_hpa !== null;
  byId("now-pressure-tile").hidden = !hasPressure;
  if (!hasPressure) return;
  byId("now-pressure").textContent = `${current.pressure_hpa.toFixed(1)} hPa`;
  byId("now-pressure-note").textContent = describePressure(current.pressure_change);
}

function describePressure(change) {
  if (!change) return "";
  const sign = change.hpa > 0 ? "+" : "";
  return `${PRESSURE_TRENDS[change.trend]} (${sign}${change.hpa.toFixed(1)} in 3 h)`;
}

function showPattern({ range, timezone, weekly_pattern }, units, color) {
  // Within a single day the pattern would only repeat the temperature chart.
  const hasPattern = range !== "24h";
  byId("pattern").hidden = !hasPattern;
  if (!hasPattern) return;
  byId("pattern-note").textContent = `Average for each hour, ${timezone} time`;
  drawPattern(byId("pattern-chart"), {
    cells: weekly_pattern.map((cell) => ({ ...cell, value: temperatureIn(units, cell.temperature_c) })),
    unit: temperatureSymbol(units),
    color,
  });
}

// All sensors

export function showComparison({ insights, sensors }, units, onSelect) {
  byId("current").hidden = true;
  const sources = sensors.map((sensor, index) => ({
    ...sensor,
    color: sensorColor(index),
    points: withTimes(sensor.series),
    stepSeconds: sensor.step_seconds,
  }));
  const recorded = sources.filter(({ summary }) => summary);
  if (recorded.length === 0) {
    showEmpty("No sensor has readings in this period. Try a longer one.");
    return;
  }
  showSections({ isComparison: true });

  const span = timeSpan(recorded);
  const formats = timeFormats(sensors[0].timezone, sensors[0].range, span.to - span.from);
  byId("insights").replaceChildren(...insights.map((text) => element("li", text)));
  byId("series-note").textContent = "Averages for each sensor. Select a sensor above to see its lows and highs.";
  byId("legend").replaceChildren(...recorded.map(({ name, color }) => {
    const item = element("li");
    item.append(swatch(color), name);
    return item;
  }));
  drawLines(byId("series-charts"), {
    panels: metricsIn(units).map((metric) => comparisonPanel(metric, recorded)).filter(({ series }) => series.length),
    isComparison: true,
    formats,
    ...span,
  });
  fillSensorTable(sources, units, onSelect);
  fillComparisonTable(recorded, units, formats);
  byId("quality").textContent = "";
}

function comparisonPanel(metric, sources) {
  const series = sources.map((source) => chartSeries(metric, source)).filter(({ points }) => points.length);
  const isPartial = series.length > 0 && series.length < sources.length;
  return { ...metric, series, note: isPartial ? `measured by ${series.map(({ name }) => name).join(", ")} only` : undefined };
}

function fillSensorTable(sources, units, onSelect) {
  const rows = sources.map(({ id, name, color, summary, conditions, quality, timezone }) => {
    const open = element("button", undefined, "link");
    open.type = "button";
    open.append(swatch(color), name);
    open.addEventListener("click", () => onSelect(id));
    if (!summary) return [open, "No readings in this period", "", "", "", ""];
    const { temperature_c, humidity } = summary;
    return [
      open,
      formatTemperature(units, temperature_c.avg),
      `${temperatureIn(units, temperature_c.min).toFixed(1)} to ${temperatureIn(units, temperature_c.max).toFixed(1)}`,
      `${humidity.avg.toFixed(0)}%`,
      conditionMeter(conditions, color),
      describeRecording(quality, timezone),
    ];
  });
  fillTable(byId("sensor-table"), ["Sensor", "Average", "Low to high", "Humidity", "Conditions", "Readings received"], rows);
}

/** How much of the time was good: comfortable in a room, dry in a crawlspace. */
function conditionMeter([{ condition, share }], color) {
  const meter = element("span", undefined, "meter");
  const track = element("i");
  const fill = element("i");
  fill.style.width = `${share * 100}%`;
  fill.style.background = color;
  track.append(fill);
  meter.append(track, element("span", `${percent(share)} ${CONDITION_NAMES[condition].toLowerCase()}`));
  return meter;
}

function describeRecording({ coverage, recording_since }, timeZone) {
  if (!recording_since) return percent(coverage);
  return `${percent(coverage)} since ${dayIn(timeZone, recording_since)}`;
}

function dayIn(timeZone, instant) {
  return new Intl.DateTimeFormat("en-US", { timeZone, month: "short", day: "numeric" }).format(Date.parse(instant));
}

/** One row per step of the slowest sensor, so that every column can have a value. */
function fillComparisonTable(sources, units, formats) {
  const stepSeconds = Math.max(...sources.map((source) => source.stepSeconds));
  const times = new Set(sources.filter((s) => s.stepSeconds === stepSeconds).flatMap(({ points }) => points.map(({ time }) => time)));
  // Hours before the slowest sensor existed still deserve rows.
  for (const { points } of sources) for (const { time } of points) if (time % (stepSeconds * 1000) === 0) times.add(time);
  const cells = ({ points, stepSeconds: step }, time) => {
    const point = pointAt(points, time, step);
    return point ? [temperatureIn(units, point.temperature_c.avg).toFixed(1), point.humidity.avg.toFixed(0)] : ["–", "–"];
  };
  fillTable(
    byId("table"),
    ["Starting", ...sources.flatMap(({ name }) => [`${name}, ${temperatureSymbol(units)}`, `${name}, %`])],
    [...times].sort((a, b) => a - b).map((time) => [formats.point(time), ...sources.flatMap((source) => cells(source, time))]),
  );
}
