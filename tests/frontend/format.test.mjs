import assert from "node:assert/strict";
import { test } from "node:test";
import { dewPointFeel, nearestIndex, niceTicks, percent, relativeAge, splitAtGaps, temperatureIn, timeFormats } from "../../static/format.js";

const points = (...times) => times.map((time) => ({ time }));

test("converts temperatures", () => {
  assert.equal(temperatureIn("imperial", 100), 212);
  assert.equal(temperatureIn("metric", 21.5), 21.5);
});

test("ticks are round and cover the data", () => {
  assert.deepEqual(niceTicks(67.3, 74.1), [66, 68, 70, 72, 74, 76]);
  assert.deepEqual(niceTicks(0.12, 0.31), [0.1, 0.15, 0.2, 0.25, 0.3, 0.35]);
  assert.deepEqual(niceTicks(-3, 3), [-4, -2, 0, 2, 4]);
});

test("ticks handle a constant series", () => {
  const ticks = niceTicks(1013, 1013);
  assert.ok(ticks.length >= 2 && ticks[0] <= 1013 && ticks.at(-1) >= 1013);
});

test("lines break at outages only", () => {
  const segments = splitAtGaps(points(0, 60_000, 120_000, 600_000), 60);
  assert.deepEqual(segments.map((s) => s.length), [3, 1]);
  assert.deepEqual(splitAtGaps([], 60), []);
});

test("finds the nearest point", () => {
  const series = points(0, 10, 20);
  assert.deepEqual([-5, 4, 6, 14, 16, 99].map((t) => nearestIndex(series, t)), [0, 0, 1, 1, 2, 2]);
});

test("partial shares never round to all or nothing", () => {
  assert.deepEqual([0, 0.001, 0.5, 0.999, 1].map(percent), ["0%", "<1%", "50%", ">99%", "100%"]);
});

test("describes ages and dew points", () => {
  assert.deepEqual([5e3, 5 * 6e4, 3 * 36e5, 5 * 864e5].map(relativeAge), ["less than a minute ago", "5 min ago", "3 h ago", "5 days ago"]);
  assert.deepEqual([0, 10, 18, 22].map(dewPointFeel), ["Dry air", "Pleasant", "Slightly muggy", "Muggy"]);
});

test("formats times in the configured zone, not the browser's", () => {
  const formats = timeFormats("America/Chicago", "7d");
  assert.match(formats.point(Date.parse("2026-12-14T03:00:00Z")), /Sun, Dec 13.*9:00\sPM/);
});
