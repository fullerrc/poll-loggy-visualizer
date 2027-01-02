import { nearestIndex, niceTicks, percent, pointAt, splitAtGaps, spreadOut, timeTicks } from "./format.js";

const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const LINE = { height: 180, left: 48, right: 64, top: 8, bottom: 24 };
const LABEL_HEIGHT = 15;
/** Below this the names would squeeze the plot, and the legend is close by anyway. */
const NAMED_LINES_MIN_WIDTH = 600;
const CELL = { height: 24, left: 36, top: 4, bottom: 22, gap: 2 };

const tooltip = document.getElementById("tooltip");

function svg(name, attributes = {}, text) {
  const node = document.createElementNS("http://www.w3.org/2000/svg", name);
  for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, value);
  if (text !== undefined) node.textContent = text;
  return node;
}

export function element(name, text, className) {
  const node = document.createElement(name);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function showTooltip(x, y, title, rows) {
  tooltip.replaceChildren(
    element("p", title),
    ...rows.map(({ color, value, name }) => {
      const row = element("div");
      const key = element("i");
      key.style.background = color;
      row.append(key, element("strong", value), element("span", name));
      return row;
    }),
  );
  tooltip.hidden = false;
  const { width, height } = tooltip.getBoundingClientRect();
  const left = x + 16 + width > innerWidth ? x - 16 - width : x + 16;
  const top = Math.min(Math.max(y - height / 2, 8), innerHeight - height - 8);
  tooltip.style.transform = `translate(${Math.max(left, 8)}px, ${top}px)`;
}

function hideTooltip() {
  tooltip.hidden = true;
}

/**
 * Stacked line charts sharing one time axis and one crosshair.
 *
 * Each panel is { name, unit, digits, note, series }, and each of its series is
 * { name, color, stepSeconds, points: [{ time, avg, min, max }] }. Series may have different steps.
 * A comparison labels lines with their names and lists one chart's values at the crosshair;
 * otherwise every chart holds one line, drawn with its range, and the crosshair reads all of them.
 */
export function drawLines(container, { panels, from, to, formats, isComparison = false }) {
  const width = container.clientWidth;
  const names = panels.flatMap((panel) => panel.series.map(({ name }) => shorten(name)));
  const hasNames = isComparison && width >= NAMED_LINES_MIN_WIDTH;
  const margin = hasNames ? 20 + Math.max(...names.map((name) => name.length)) * 7 : isComparison ? 12 : LINE.right;
  const right = width - margin;
  const x = (time) => LINE.left + ((time - from) / (to - from)) * (right - LINE.left);
  const frame = { width, right, x, from, to, formats, hasNames, isComparison };
  const charts = panels.map((panel) => lineChart(panel, frame));
  container.replaceChildren(...charts.map((chart) => chart.node));

  const times = [...new Set(panels.flatMap((panel) => panel.series.flatMap(({ points }) => points.map(({ time }) => time))))]
    .sort((a, b) => a - b);
  const moments = times.map((time) => ({ time }));
  let selected = moments.length - 1;

  const select = (index, chart, clientX, clientY) => {
    selected = index;
    const { time } = moments[index];
    for (const other of charts) other.mark(time);
    const rows = isComparison ? comparisonRows(chart.panel, time) : panels.map((panel) => valueRow(panel, panel.series[0], panel.name, time));
    showTooltip(clientX, clientY, formats.point(time), rows);
  };
  const clear = () => {
    for (const chart of charts) chart.mark(null);
    hideTooltip();
  };
  for (const chart of charts) {
    const { node } = chart;
    const selectAtMark = (index) => {
      const box = node.getBoundingClientRect();
      select(index, chart, box.left + x(moments[index].time), box.top + box.height / 2);
    };
    node.addEventListener("pointermove", (event) => {
      const offset = event.clientX - node.getBoundingClientRect().left;
      const time = from + ((offset - LINE.left) / (right - LINE.left)) * (to - from);
      select(nearestIndex(moments, time), chart, event.clientX, event.clientY);
    });
    node.addEventListener("pointerleave", clear);
    node.addEventListener("focus", () => selectAtMark(selected));
    node.addEventListener("blur", clear);
    node.addEventListener("keydown", (event) => {
      const move = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
      if (!move) return;
      event.preventDefault();
      selectAtMark(Math.min(Math.max(selected + move, 0), moments.length - 1));
    });
  }
}

/** Highest first, the order in which the lines cross the crosshair. */
function comparisonRows(panel, time) {
  const valueOf = (series) => pointAt(series.points, time, series.stepSeconds)?.avg ?? -Infinity;
  return panel.series
    .toSorted((a, b) => valueOf(b) - valueOf(a))
    .map((series) => valueRow(panel, series, series.name, time));
}

function valueRow({ digits, unit }, { points, stepSeconds, color }, name, time) {
  const point = pointAt(points, time, stepSeconds);
  return { color, name, value: point ? `${point.avg.toFixed(digits)}${unit}` : "–" };
}

const shorten = (name) => (name.length > 18 ? `${name.slice(0, 17)}…` : name);

function lineChart(panel, { width, right, x, from, to, formats, hasNames, isComparison }) {
  const { name, unit, digits, note, series } = panel;
  const points = series.flatMap((line) => line.points);
  const [low, high] = isComparison ? ["avg", "avg"] : ["min", "max"];
  const ticks = niceTicks(Math.min(...points.map((p) => p[low])), Math.max(...points.map((p) => p[high])));
  const bottom = LINE.height - LINE.bottom;
  const y = (value) => bottom - ((value - ticks[0]) / (ticks.at(-1) - ticks[0])) * (bottom - LINE.top);

  const drawing = svg("svg", { height: LINE.height, "aria-hidden": "true" });
  for (const tick of ticks) {
    drawing.append(
      svg("line", { class: tick === ticks[0] ? "axis" : "grid", x1: LINE.left, x2: right, y1: y(tick), y2: y(tick) }),
      svg("text", { x: LINE.left - 8, y: y(tick) + 4, "text-anchor": "end" }, tick.toLocaleString("en-US")),
    );
  }
  for (const time of timeTicks(from, to, Math.max(2, Math.min(8, Math.floor(width / 110))), formats.offset)) {
    drawing.append(svg("text", { x: x(time), y: LINE.height - 4, "text-anchor": "middle" }, formats.tick(time)));
  }
  for (const line of series) {
    for (const segment of splitAtGaps(line.points, line.stepSeconds)) {
      drawing.append(...segmentMarks(segment, line.color, x, y, !isComparison));
    }
  }
  drawing.append(...(isComparison ? endNames(series, { x, y, from, to, bottom, hasNames }) : endValue(series[0], digits, x, y)));

  const crosshair = svg("line", { class: "crosshair", y1: LINE.top, y2: bottom, visibility: "hidden" });
  const markers = series.map(({ color }) => svg("circle", { class: "dot", r: 5, fill: color, visibility: "hidden" }));
  drawing.append(crosshair, ...markers);

  const node = element("div", undefined, "chart");
  node.tabIndex = 0;
  node.setAttribute("role", "img");
  node.setAttribute("aria-label", `${name} over time. Use the left and right arrow keys to read values, or open the table below.`);
  const title = element("h3", `${name} `);
  title.append(element("small", note ? `${unit.trim()}, ${note}` : unit.trim()));
  node.append(title, drawing);

  const mark = (time) => {
    place(crosshair, time === null ? null : { x1: x(time), x2: x(time) });
    series.forEach((line, index) => {
      const point = time === null ? undefined : pointAt(line.points, time, line.stepSeconds);
      place(markers[index], point ? { cx: x(point.time), cy: y(point.avg) } : null);
    });
  };
  return { node, panel, mark };
}

function place(mark, attributes) {
  mark.setAttribute("visibility", attributes ? "visible" : "hidden");
  for (const [key, value] of Object.entries(attributes ?? {})) mark.setAttribute(key, value);
}

function endValue({ points, color }, digits, x, y) {
  const last = points.at(-1);
  return [
    svg("circle", { class: "dot", cx: x(last.time), cy: y(last.avg), r: 5, fill: color }),
    svg("text", { class: "direct-label", x: x(last.time) + 10, y: y(last.avg) + 4 }, last.avg.toFixed(digits)),
  ];
}

/** Names beside the lines that reach the right edge. The legend covers the ones that stopped. */
function endNames(series, { x, y, from, to, bottom, hasNames }) {
  const dots = series.map(({ points, color }) => {
    const last = points.at(-1);
    return svg("circle", { class: "dot", cx: x(last.time), cy: y(last.avg), r: 5, fill: color });
  });
  const reaching = series.filter(({ points }) => to - points.at(-1).time <= (to - from) * 0.05);
  if (!hasNames || reaching.length * LABEL_HEIGHT > bottom) return dots;
  const heights = spreadOut(reaching.map(({ points }) => y(points.at(-1).avg)), LABEL_HEIGHT, LINE.top, bottom);
  const labels = reaching.map(({ name }, index) => svg("text", { class: "direct-label", x: x(to) + 12, y: heights[index] + 4 }, shorten(name)));
  return [...dots, ...labels];
}

function segmentMarks(segment, color, x, y, hasBand) {
  if (segment.length === 1) {
    const [point] = segment;
    return [svg("circle", { cx: x(point.time), cy: y(point.avg), r: 2, fill: color })];
  }
  const path = (pick) => segment.map((p) => `${x(p.time).toFixed(1)},${y(p[pick]).toFixed(1)}`);
  const line = svg("polyline", { class: "line", points: path("avg").join(" "), stroke: color });
  if (!hasBand) return [line];
  return [svg("polygon", { class: "band", points: [...path("max"), ...path("min").reverse()].join(" "), fill: color }), line];
}

/** Weekday by hour heatmap. `cells` hold { weekday, hour, value }. */
export function drawPattern(container, { cells, unit, color }) {
  const values = cells.map((cell) => cell.value);
  const low = Math.min(...values);
  const high = Math.max(...values);
  const size = (container.clientWidth - CELL.left) / 24;
  const bottom = CELL.top + WEEKDAYS.length * CELL.height;

  const drawing = svg("svg", { height: bottom + CELL.bottom, role: "group", "aria-label": "Average temperature by weekday and hour" });
  WEEKDAYS.forEach((name, row) => {
    drawing.append(svg("text", { x: 0, y: CELL.top + row * CELL.height + 16 }, name));
  });
  for (const hour of [0, 6, 12, 18]) {
    drawing.append(svg("text", { x: CELL.left + hour * size, y: bottom + 16 }, hourName(hour)));
  }
  for (const cell of cells) {
    const strength = 12 + 88 * ((cell.value - low) / (high - low || 1));
    const label = `${WEEKDAYS[cell.weekday]}, ${hourName(cell.hour)}`;
    const value = `${cell.value.toFixed(1)}${unit}`;
    const mark = svg("rect", {
      class: "cell", tabindex: -1, rx: 3, "aria-label": `${label}: ${value}`,
      x: CELL.left + cell.hour * size, y: CELL.top + cell.weekday * CELL.height,
      width: Math.max(size - CELL.gap, 1), height: CELL.height - CELL.gap,
    });
    mark.style.fill = `color-mix(in oklab, ${color} ${strength.toFixed(1)}%, var(--surface))`;
    const show = () => {
      const box = mark.getBoundingClientRect();
      showTooltip(box.right, box.top + box.height / 2, label, [{ color, value, name: "average" }]);
    };
    for (const type of ["pointerenter", "focus"]) mark.addEventListener(type, show);
    for (const type of ["pointerleave", "blur"]) mark.addEventListener(type, hideTooltip);
    drawing.append(mark);
  }
  enableArrowKeys(drawing, cells);

  const scale = element("div", undefined, "scale note");
  scale.append(element("span", `${low.toFixed(1)}${unit}`), element("i"), element("span", `${high.toFixed(1)}${unit}`));
  container.replaceChildren(drawing, scale);
}

/** One tab stop for the whole grid; arrow keys move between cells. */
function enableArrowKeys(drawing, cells) {
  const marks = [...drawing.querySelectorAll(".cell")];
  marks[0]?.setAttribute("tabindex", 0);
  drawing.addEventListener("keydown", (event) => {
    const move = { ArrowLeft: [0, -1], ArrowRight: [0, 1], ArrowUp: [-1, 0], ArrowDown: [1, 0] }[event.key];
    const current = cells[marks.indexOf(event.target)];
    if (!move || !current) return;
    event.preventDefault();
    const next = cells.findIndex((c) => c.weekday === current.weekday + move[0] && c.hour === current.hour + move[1]);
    if (next < 0) return;
    event.target.setAttribute("tabindex", -1);
    marks[next].setAttribute("tabindex", 0);
    marks[next].focus();
  });
}

function hourName(hour) {
  return `${hour % 12 || 12} ${hour < 12 ? "AM" : "PM"}`;
}

/** Labeled bars on a common 0 to 100% scale. */
export function drawShares(container, shares) {
  container.replaceChildren(
    ...shares.map(({ name, share }) => {
      const row = element("div", undefined, "share");
      const text = element("div");
      text.append(element("span", name), element("strong", percent(share)));
      const bar = element("i");
      bar.style.width = `${share * 100}%`;
      bar.hidden = share === 0;
      row.append(text, bar);
      return row;
    }),
  );
}
