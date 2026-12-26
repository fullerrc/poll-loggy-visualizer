import { nearestIndex, niceTicks, percent, splitAtGaps } from "./format.js";

const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const LINE = { height: 180, left: 48, right: 64, top: 8, bottom: 24 };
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
 * Each metric is { name, unit, color, digits, stat(point) -> { avg, min, max } }.
 */
export function drawLines(container, { points, metrics, from, to, stepSeconds, formats }) {
  const width = container.clientWidth;
  const right = width - LINE.right;
  const x = (time) => LINE.left + ((time - from) / (to - from)) * (right - LINE.left);
  const charts = metrics.map((metric) => lineChart(metric, { points, width, x, from, to, stepSeconds, formats }));
  container.replaceChildren(...charts.map((chart) => chart.node));

  let selected = points.length - 1;
  const select = (index, clientX, clientY) => {
    selected = index;
    const point = points[index];
    for (const chart of charts) chart.mark(point);
    const rows = metrics.map((metric) => ({
      color: metric.color,
      name: metric.name,
      value: withUnit(metric, metric.stat(point).avg),
    }));
    showTooltip(clientX, clientY, formats.point(point.time), rows);
  };
  const clear = () => {
    for (const chart of charts) chart.mark(null);
    hideTooltip();
  };
  for (const { node } of charts) {
    const selectAtMark = (index) => {
      const box = node.getBoundingClientRect();
      select(index, box.left + x(points[index].time), box.top + box.height / 2);
    };
    node.addEventListener("pointermove", (event) => {
      const offset = event.clientX - node.getBoundingClientRect().left;
      const time = from + ((offset - LINE.left) / (right - LINE.left)) * (to - from);
      select(nearestIndex(points, time), event.clientX, event.clientY);
    });
    node.addEventListener("pointerleave", clear);
    node.addEventListener("focus", () => selectAtMark(selected));
    node.addEventListener("blur", clear);
    node.addEventListener("keydown", (event) => {
      const move = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
      if (!move) return;
      event.preventDefault();
      selectAtMark(Math.min(Math.max(selected + move, 0), points.length - 1));
    });
  }
}

function withUnit(metric, value) {
  return `${value.toFixed(metric.digits)}${metric.unit}`;
}

function lineChart(metric, { points, width, x, from, to, stepSeconds, formats }) {
  const stats = points.map(metric.stat);
  const ticks = niceTicks(Math.min(...stats.map((s) => s.min)), Math.max(...stats.map((s) => s.max)));
  const bottom = LINE.height - LINE.bottom;
  const y = (value) => bottom - ((value - ticks[0]) / (ticks.at(-1) - ticks[0])) * (bottom - LINE.top);

  const drawing = svg("svg", { height: LINE.height, "aria-hidden": "true" });
  for (const tick of ticks) {
    drawing.append(
      svg("line", { class: tick === ticks[0] ? "axis" : "grid", x1: LINE.left, x2: width - LINE.right, y1: y(tick), y2: y(tick) }),
      svg("text", { x: LINE.left - 8, y: y(tick) + 4, "text-anchor": "end" }, tick.toLocaleString("en-US")),
    );
  }
  for (const time of timeTicks(from, to, width)) {
    drawing.append(svg("text", { x: x(time), y: LINE.height - 4, "text-anchor": "middle" }, formats.tick(time)));
  }
  for (const segment of splitAtGaps(points, stepSeconds)) drawing.append(...segmentMarks(segment, metric, x, y));

  const last = points.at(-1);
  const lastValue = metric.stat(last).avg;
  drawing.append(
    svg("circle", { class: "dot", cx: x(last.time), cy: y(lastValue), r: 5, fill: metric.color }),
    svg("text", { class: "direct-label", x: x(last.time) + 10, y: y(lastValue) + 4 }, lastValue.toFixed(metric.digits)),
  );

  const crosshair = svg("line", { class: "crosshair", y1: LINE.top, y2: bottom, visibility: "hidden" });
  const marker = svg("circle", { class: "dot", r: 5, fill: metric.color, visibility: "hidden" });
  drawing.append(crosshair, marker);

  const node = element("div", undefined, "chart");
  node.tabIndex = 0;
  node.setAttribute("role", "img");
  node.setAttribute("aria-label", `${metric.name} over time. Use the left and right arrow keys to read values, or open the table below.`);
  const title = element("h3", `${metric.name} `);
  title.append(element("small", metric.unit.trim()));
  node.append(title, drawing);

  const mark = (point) => {
    const visibility = point ? "visible" : "hidden";
    crosshair.setAttribute("visibility", visibility);
    marker.setAttribute("visibility", visibility);
    if (!point) return;
    crosshair.setAttribute("x1", x(point.time));
    crosshair.setAttribute("x2", x(point.time));
    marker.setAttribute("cx", x(point.time));
    marker.setAttribute("cy", y(metric.stat(point).avg));
  };
  return { node, mark };
}

function segmentMarks(segment, metric, x, y) {
  if (segment.length === 1) {
    const [point] = segment;
    return [svg("circle", { cx: x(point.time), cy: y(metric.stat(point).avg), r: 2, fill: metric.color })];
  }
  const path = (pick) => segment.map((p) => `${x(p.time).toFixed(1)},${y(metric.stat(p)[pick]).toFixed(1)}`);
  return [
    svg("polygon", { class: "band", points: [...path("max"), ...path("min").reverse()].join(" "), fill: metric.color }),
    svg("polyline", { class: "line", points: path("avg").join(" "), stroke: metric.color }),
  ];
}

function timeTicks(from, to, width) {
  const count = Math.max(2, Math.min(7, Math.floor(width / 120)));
  return Array.from({ length: count }, (_, i) => from + ((i + 0.5) * (to - from)) / count);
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
