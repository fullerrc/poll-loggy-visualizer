import { drawLines, drawPattern, drawShares, element } from "./charts.js";
import { dewPointFeel, percent, relativeAge, temperatureIn, temperatureSymbol, timeFormats } from "./format.js";

const REFRESH_MS = 60_000;
const PRESSURE_TRENDS = {
  falling_fast: "Falling fast: a storm may be near",
  falling: "Falling: less settled weather",
  steady: "Steady",
  rising: "Rising: weather improving",
  rising_fast: "Rising fast: often windy, then clear",
};
const COMFORT_NAMES = {
  comfortable: "Comfortable",
  too_cold: "Too cold",
  too_warm: "Too warm",
  too_dry: "Too dry",
  too_humid: "Too humid",
};

const byId = (id) => document.getElementById(id);
const filters = byId("filters");
let overview = null;
let latestRequest = 0;

const selection = () => Object.fromEntries(new FormData(filters));

async function fetchJson(path) {
  const response = await fetch(path);
  if (!response.ok) throw new Error(`${path} answered ${response.status}`);
  return response.json();
}

function showCurrent({ current }) {
  byId("current").hidden = !current;
  if (!current) {
    byId("status").textContent = "Waiting for the first reading";
    return;
  }
  const { units } = selection();
  const temperature = (celsius) => `${temperatureIn(units, celsius).toFixed(1)}${temperatureSymbol(units)}`;
  const age = relativeAge(Date.now() - Date.parse(current.recorded_at));
  byId("status").textContent = current.stale ? `⚠ No new readings. The last one arrived ${age}.` : `Updated ${age}`;
  byId("now-temperature").textContent = temperature(current.temperature_c);
  byId("now-humidity").textContent = `${current.humidity.toFixed(0)}%`;
  byId("now-dew-point").textContent = temperature(current.dew_point_c);
  byId("now-dew-note").textContent = dewPointFeel(current.dew_point_c);
  byId("now-pressure").textContent = `${current.pressure_hpa.toFixed(1)} hPa`;
  byId("now-pressure-note").textContent = describePressure(current.pressure_change);
}

function describePressure(change) {
  if (!change) return "";
  const sign = change.hpa > 0 ? "+" : "";
  return `${PRESSURE_TRENDS[change.trend]} (${sign}${change.hpa.toFixed(1)} in 3 h)`;
}

function showOverview() {
  const isEmpty = !overview.summary;
  byId("empty").hidden = !isEmpty;
  byId("overview").hidden = isEmpty;
  if (isEmpty) return;

  const { units } = selection();
  const unit = temperatureSymbol(units);
  const inUnits = (stat) => ({
    avg: temperatureIn(units, stat.avg),
    min: temperatureIn(units, stat.min),
    max: temperatureIn(units, stat.max),
  });
  const metrics = [
    { name: "Temperature", unit, digits: 1, color: "var(--temperature)", stat: (p) => inUnits(p.temperature_c) },
    { name: "Humidity", unit: "%", digits: 0, color: "var(--humidity)", stat: (p) => p.humidity },
    { name: "Pressure", unit: " hPa", digits: 1, color: "var(--pressure)", stat: (p) => p.pressure_hpa },
  ];
  const points = overview.series.map((point) => ({ ...point, time: Date.parse(point.start) }));
  const formats = timeFormats(overview.timezone, overview.range);

  byId("insights").replaceChildren(...overview.insights.map((text) => element("li", text)));
  drawLines(byId("series-charts"), {
    points,
    metrics,
    formats,
    // The first bucket can start slightly before the period does.
    from: Math.min(Date.parse(overview.from), points[0].time),
    to: Date.parse(overview.to),
    stepSeconds: overview.step_seconds,
  });
  // Within a single day the pattern would only repeat the temperature chart.
  const hasPattern = overview.range !== "24h";
  byId("pattern").hidden = !hasPattern;
  if (hasPattern) drawPattern(byId("pattern-chart"), {
    cells: overview.weekly_pattern.map((cell) => ({ ...cell, value: temperatureIn(units, cell.temperature_c) })),
    unit,
    color: "var(--temperature)",
  });
  byId("pattern-note").textContent = `Average for each hour, ${overview.timezone} time`;
  drawShares(byId("comfort-chart"), overview.comfort.map(({ comfort, share }) => ({ name: COMFORT_NAMES[comfort], share })));
  fillTable(points, metrics, units, formats);
  const { readings, expected_readings, coverage } = overview.quality;
  byId("quality").textContent =
    `${readings.toLocaleString("en-US")} of about ${expected_readings.toLocaleString("en-US")} expected readings (${percent(coverage)}).`;
}

function fillTable(points, metrics, units, formats) {
  const head = element("thead");
  const headings = element("tr");
  headings.append(element("th", "Starting"));
  for (const { name, unit } of metrics) headings.append(element("th", `${name}, ${unit.trim()}`), element("th", "Low to high"));
  headings.append(element("th", `Dew point, ${temperatureSymbol(units)}`));
  head.append(headings);

  const body = element("tbody");
  for (const point of points) {
    const row = element("tr");
    row.append(element("td", formats.point(point.time)));
    for (const { stat, digits } of metrics) {
      const { avg, min, max } = stat(point);
      row.append(element("td", avg.toFixed(digits)), element("td", `${min.toFixed(digits)} to ${max.toFixed(digits)}`));
    }
    row.append(element("td", temperatureIn(units, point.dew_point_c).toFixed(1)));
    body.append(row);
  }
  byId("table").replaceChildren(head, body);
}

async function refresh() {
  const request = ++latestRequest;
  byId("overview").classList.add("loading");
  try {
    const [current, nextOverview] = await Promise.all([
      fetchJson("/api/v1/current"),
      fetchJson(`/api/v1/overview?${new URLSearchParams(selection())}`),
    ]);
    if (request !== latestRequest) return;
    overview = nextOverview;
    showCurrent(current);
    showOverview();
    byId("error").hidden = true;
  } catch (error) {
    if (request !== latestRequest) return;
    console.error(error);
    byId("status").textContent = "Not up to date";
    byId("error").textContent = "Couldn't load the readings. Trying again within a minute.";
    byId("error").hidden = false;
  } finally {
    if (request === latestRequest) byId("overview").classList.remove("loading");
  }
}

function restoreSelection() {
  const query = new URLSearchParams(location.search);
  for (const name of ["range", "units"]) {
    const wanted = query.get(name);
    const option = [...filters.elements[name]].find((input) => input.value === wanted);
    if (option) option.checked = true;
  }
}

filters.addEventListener("change", () => {
  history.replaceState(null, "", `?${new URLSearchParams(selection())}`);
  refresh();
});

let resizeTimer;
let drawnWidth = innerWidth;
addEventListener("resize", () => {
  clearTimeout(resizeTimer);
  resizeTimer = setTimeout(() => {
    // Mobile browsers fire resize when their toolbars collapse; only width affects layout.
    if (overview && innerWidth !== drawnWidth) showOverview();
    drawnWidth = innerWidth;
  }, 150);
});

restoreSelection();
refresh();
setInterval(() => { if (!document.hidden) refresh(); }, REFRESH_MS);
document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });
