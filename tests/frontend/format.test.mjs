import assert from "node:assert/strict";
import { test } from "node:test";
import { dewPointFeel, nearestIndex, niceTicks, percent, pointAt, relativeAge, splitAtGaps, spreadOut, temperatureIn, timeFormats, timeTicks } from "../../static/format.js";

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

test("reads a point only near its own step", () => {
  const series = points(0, 600_000, 1_200_000);
  assert.equal(pointAt(series, 299_999, 600).time, 0);
  assert.equal(pointAt(series, 900_001, 600).time, 1_200_000);
  assert.equal(pointAt(series, 1_500_001, 600), undefined);
  assert.equal(pointAt([], 0, 600), undefined);
});

test("labels are spread out in order and stay inside the plot", () => {
  assert.deepEqual(spreadOut([50, 10, 90], 15, 0, 100), [50, 10, 90]);
  assert.deepEqual(spreadOut([52, 50, 51], 15, 0, 100), [80, 50, 65]);
  assert.deepEqual(spreadOut([99, 100], 15, 0, 100), [85, 100]);
});

test("partial shares never round to all or nothing", () => {
  assert.deepEqual([0, 0.001, 0.5, 0.999, 1].map(percent), ["0%", "<1%", "50%", ">99%", "100%"]);
});

test("describes ages and dew points", () => {
  assert.deepEqual([5e3, 5 * 6e4, 3 * 36e5, 5 * 864e5].map(relativeAge), ["less than a minute ago", "5 min ago", "3 h ago", "5 days ago"]);
  assert.deepEqual([0, 10, 18, 22].map(dewPointFeel), ["Dry air", "Pleasant", "Slightly muggy", "Muggy"]);
});

test("formats times in the configured zone, not the browser's", () => {
  const formats = timeFormats("America/Chicago", "7d", 7 * 864e5);
  assert.match(formats.point(Date.parse("2026-12-14T03:00:00Z")), /Sun, Dec 13.*9:00\sPM/);
});

test("time ticks fall on round local times, also across a clock change", () => {
  const ticks = (range, from, to, count) => {
    const [start, end] = [Date.parse(from), Date.parse(to)];
    const { tick, offset } = timeFormats("America/Chicago", range, end - start);
    return timeTicks(start, end, count, offset).map((time) => [new Date(time).toISOString().slice(0, 16), tick(time).replace(/\s/, " ")]);
  };
  assert.deepEqual(ticks("24h", "2026-12-14T03:20:00Z", "2026-12-15T03:20:00Z", 4), [
    ["2026-12-14T06:00", "12 AM"], ["2026-12-14T12:00", "6 AM"], ["2026-12-14T18:00", "12 PM"], ["2026-12-15T00:00", "6 PM"],
  ]);
  // US clocks fall back on 2026-11-01.
  assert.deepEqual(ticks("7d", "2026-10-31T00:00:00Z", "2026-11-03T12:00:00Z", 7), [
    ["2026-10-31T05:00", "Oct 31"], ["2026-11-01T05:00", "Nov 1"], ["2026-11-02T06:00", "Nov 2"], ["2026-11-03T06:00", "Nov 3"],
  ]);
});

test("axis labels suit the time span drawn, not the period asked for", () => {
  const tick = (range, days) => timeFormats("UTC", range, days * 864e5).tick(Date.parse("2026-12-14T03:00:00Z"));
  assert.match(tick("7d", 7), /^Dec 14$/);
  assert.match(tick("7d", 0.8), /^3\sAM$/);
  assert.match(tick("1y", 365), /^Dec 26$/);
  assert.match(tick("1y", 40), /^Dec 14$/);
});
