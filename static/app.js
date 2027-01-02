// What is selected, when to load it, and which view shows it.

import { relativeAge } from "./format.js";
import { showCards, showComparison, showNothing, showSensor } from "./views.js";

const REFRESH_MS = 60_000;

const byId = (id) => document.getElementById(id);
const filters = byId("filters");

/** Redraws the last loaded view, for example after a resize. */
let redraw = null;
let latestRequest = 0;
/** A sensor identifier, or "" for all of them. */
let selectedSensor = "";

const option = (name) => filters.elements[name].value;

async function fetchJson(path, parameters = {}) {
  const response = await fetch(`${path}?${new URLSearchParams(parameters)}`);
  if (!response.ok) throw new Error(`${path} answered ${response.status}`);
  return response.json();
}

async function refresh() {
  const request = ++latestRequest;
  const isCurrent = () => request === latestRequest;
  byId("view").classList.add("loading");
  try {
    const { sensors } = await fetchJson("/api/v1/sensors");
    if (!isCurrent()) return;
    // Also covers a bookmark for a sensor that no longer exists.
    if (!sensors.some(({ id }) => id === selectedSensor)) selectedSensor = "";
    if (sensors.length === 1) selectedSensor = sensors[0].id;
    const units = option("units");
    showStatus(sensors);
    showCards(sensors, selectedSensor, units);

    const draw = await loadView(sensors, { range: option("range"), units });
    if (!isCurrent()) return;
    redraw = draw;
    redraw();
    byId("error").hidden = true;
  } catch (error) {
    if (!isCurrent()) return;
    console.error(error);
    byId("status").textContent = "Not up to date";
    byId("error").textContent = "Couldn't load the readings. Trying again within a minute.";
    byId("error").hidden = false;
  } finally {
    if (isCurrent()) byId("view").classList.remove("loading");
  }
}

/** Resolves to a function that draws the selected view. */
async function loadView(sensors, query) {
  if (sensors.length === 0) return showNothing;
  const index = sensors.findIndex(({ id }) => id === selectedSensor);
  if (index >= 0) {
    const overview = await fetchJson("/api/v1/overview", { ...query, sensor: selectedSensor });
    return () => showSensor(sensors[index], index, overview, query.units);
  }
  const comparison = await fetchJson("/api/v1/comparison", query);
  return () => showComparison(comparison, query.units, select);
}

function showStatus(sensors) {
  const latest = Math.max(...sensors.map(({ current }) => (current ? Date.parse(current.recorded_at) : 0)));
  const silent = sensors.filter(({ current }) => !current || current.stale).length;
  const age = relativeAge(Date.now() - latest);
  byId("status").textContent =
    !latest || latest < 0 ? "Waiting for the first reading"
    : silent === sensors.length ? `⚠ No new readings. The last one arrived ${age}.`
    : silent > 0 ? `⚠ ${silent} of ${sensors.length} sensors stopped reporting`
    : `Updated ${age}`;
}

function select(sensor) {
  selectedSensor = sensor;
  saveSelection("pushState");
  refresh();
  filters.scrollIntoView({ block: "start" });
}

function saveSelection(method) {
  const query = new URLSearchParams({ range: option("range"), units: option("units") });
  if (selectedSensor) query.set("sensor", selectedSensor);
  history[method](null, "", `?${query}`);
}

function restoreSelection() {
  const query = new URLSearchParams(location.search);
  for (const name of ["range", "units"]) {
    const wanted = [...filters.elements[name]].find((input) => input.value === query.get(name));
    if (wanted) wanted.checked = true;
  }
  selectedSensor = query.get("sensor") ?? "";
}

filters.addEventListener("change", ({ target }) => {
  const isSensor = target.name === "sensor";
  if (isSensor) selectedSensor = target.value;
  // Opening a sensor feels like opening a page, so Back should return from it.
  saveSelection(isSensor ? "pushState" : "replaceState");
  refresh();
});
filters.addEventListener("submit", (event) => event.preventDefault());
addEventListener("popstate", () => {
  // Back leaves a sensor; it doesn't undo the period or units chosen there.
  selectedSensor = new URLSearchParams(location.search).get("sensor") ?? "";
  saveSelection("replaceState");
  refresh();
});

let resizeTimer;
let drawnWidth = innerWidth;
addEventListener("resize", () => {
  clearTimeout(resizeTimer);
  resizeTimer = setTimeout(() => {
    // Mobile browsers fire resize when their toolbars collapse; only width affects layout.
    if (innerWidth !== drawnWidth) redraw?.();
    drawnWidth = innerWidth;
  }, 150);
});

restoreSelection();
refresh();
setInterval(() => { if (!document.hidden) refresh(); }, REFRESH_MS);
document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });
