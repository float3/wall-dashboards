import { byId, clock as hours, find, load, say } from "./common";

interface Measure {
  key: string;
  name: string;
  unit: string;
  color: string;
  digits: number;
  minSpan: number;
  floor?: number;
  ceil?: number;
}

type Row = { t: number } & Record<string, unknown>;
type Bound = "min" | "max";
type Limit = Partial<Record<Bound, number>>;

interface Air {
  now: number;
  interval: number;
  readings: Row[];
  limits?: Record<string, Limit>;
  alarms?: Record<string, string>;
  muted: boolean;
  error: string | null;
}

const WINDOW = 3 * 3600;
const MEASURES: Measure[] = [
  // minSpan keeps a nearly flat measure from being zoomed in until its noise
  // looks like weather.
  { key: "pm02", name: "PM2.5", unit: "µg/m³", color: "#f0883e", floor: 0, digits: 1, minSpan: 10 },
  { key: "rco2", name: "CO₂", unit: "ppm", color: "#58a6ff", floor: 400, digits: 0, minSpan: 300 },
  { key: "atmp", name: "Temperature", unit: "°C", color: "#ff7b72", digits: 1, minSpan: 3 },
  { key: "rhum", name: "Humidity", unit: "%", color: "#79c0ff", floor: 0, ceil: 100, digits: 0, minSpan: 15 },
  { key: "pm01", name: "PM1", unit: "µg/m³", color: "#d29922", floor: 0, digits: 1, minSpan: 10 },
  { key: "pm10", name: "PM10", unit: "µg/m³", color: "#db6d28", floor: 0, digits: 1, minSpan: 10 },
  { key: "tvoc", name: "TVOC index", unit: "", color: "#3fb950", floor: 0, digits: 0, minSpan: 100 },
  { key: "nox", name: "NOx index", unit: "", color: "#bc8cff", floor: 0, digits: 0, minSpan: 20 },
];
const NAMES: Record<string, string> = Object.fromEntries(MEASURES.map(m => [m.key, m.name]));

const grid = byId("grid");
const cards = MEASURES.map(m => {
  const card = document.createElement("section");
  card.className = "card";
  card.innerHTML = `<div class="head"><span class="name">${m.name}</span>
    <span><span class="value">–</span><span class="unit">${m.unit}</span></span></div>
    <svg preserveAspectRatio="none"></svg>`;
  grid.appendChild(card);
  return { m, card };
});

// Round axis steps to 1, 2 or 5 times a power of ten.
function niceStep(span: number, count: number): number {
  const raw = span / count;
  const mag = Math.pow(10, Math.floor(Math.log10(raw)));
  const norm = raw / mag;
  return (norm < 1.5 ? 1 : norm < 3 ? 2 : norm < 7 ? 5 : 10) * mag;
}

const clock = (t: number) => hours(new Date(t * 1000));

function draw({ m, card }: typeof cards[number], { readings, now, interval }: Air,
  limit?: Limit, alarm?: string) {
  const svg = find<SVGSVGElement>(card, "svg");
  const W = svg.clientWidth, H = svg.clientHeight;
  const L = 44, R = 8, T = 8, B = 20;
  const pts = readings.flatMap((r): [number, number][] => {
    const value = r[m.key];
    return typeof value === "number" ? [[r.t, value]] : [];
  });
  const last = pts[pts.length - 1];
  find(card, ".value").textContent = last ? last[1].toFixed(m.digits) : "–";
  card.classList.toggle("alarm", Boolean(alarm));

  // Scale to percentiles rather than to the extremes. Somebody breathing near
  // the sensor sends CO₂ past 6000 ppm and humidity to 80 % for a minute or
  // two; scaling to that flattens three hours of real signal into a line along
  // the bottom. The excursion still draws, clipped, so it is not hidden.
  const sorted = pts.map(p => p[1]).sort((a, b) => a - b);
  const pct = (f: number) =>
    sorted[Math.max(0, Math.min(sorted.length - 1, Math.round(f * (sorted.length - 1))))]!;
  let lo = pts.length ? pct(0.02) : 0;
  let hi = pts.length ? pct(0.98) : 1;
  // Whatever the card is showing must be somewhere on its own chart, even when
  // that reading is itself the excursion.
  if (last) { lo = Math.min(lo, last[1]); hi = Math.max(hi, last[1]); }
  const dataLo = lo, dataHi = hi;
  if (hi - lo < 1e-9) { lo -= 1; hi += 1; }
  if (m.minSpan && hi - lo < m.minSpan) {
    const mid = (hi + lo) / 2;
    lo = mid - m.minSpan / 2;
    hi = mid + m.minSpan / 2;
  }
  const pad = (hi - lo) * 0.1;
  lo -= pad; hi += pad;
  // Keep the padding from dipping below a physical floor (or above a ceiling),
  // but never cut off data that is actually outside it.
  if (m.floor !== undefined && dataLo >= m.floor) lo = Math.max(lo, m.floor);
  if (m.ceil !== undefined && dataHi <= m.ceil) hi = Math.min(hi, m.ceil);
  const step = niceStep(hi - lo, 4);
  lo = Math.floor(lo / step) * step;
  hi = Math.ceil(hi / step) * step;

  const t0 = now - WINDOW;
  const x = (t: number) => L + (t - t0) / WINDOW * (W - L - R);
  const y = (v: number) => T + (hi - v) / (hi - lo) * (H - T - B);

  let out = "";
  for (let v = lo; v <= hi + step / 2; v += step) {
    out += `<line x1="${L}" x2="${W - R}" y1="${y(v)}" y2="${y(v)}" stroke="var(--grid)"/>`;
    out += `<text x="${L - 6}" y="${y(v) + 4}" text-anchor="end">${+v.toFixed(6)}</text>`;
  }
  const half = 1800;
  for (let t = Math.ceil(t0 / half) * half; t <= now; t += half) {
    out += `<line x1="${x(t)}" x2="${x(t)}" y1="${T}" y2="${H - B}" stroke="var(--grid)"/>`;
    out += `<text x="${x(t)}" y="${H - 4}" text-anchor="middle">${clock(t)}</text>`;
  }
  // The limits themselves, but only where they fall inside the drawn range —
  // a threshold far off the top would otherwise flatten the trace to nothing.
  for (const bound of ["min", "max"] as const) {
    const v = limit && limit[bound];
    if (typeof v !== "number" || v < lo || v > hi) continue;
    out += `<line x1="${L}" x2="${W - R}" y1="${y(v)}" y2="${y(v)}" stroke="var(--bad)"
      stroke-width="1.5" stroke-dasharray="6 4" opacity="0.8"/>`;
  }
  // A gap of more than three polls (and at least five minutes, in case the
  // poll interval changed) means the sensor was away: break the line.
  const gap = Math.max(3 * interval, 300);
  let d = "", prev: number | null = null;
  for (const [t, v] of pts) {
    d += (prev === null || t - prev > gap ? "M" : "L") + x(t).toFixed(1) + "," + y(v).toFixed(1);
    prev = t;
  }
  out += `<clipPath id="clip-${m.key}"><rect x="${L}" y="${T}" width="${W - L - R}" height="${H - T - B}"/></clipPath>`;
  out += `<path clip-path="url(#clip-${m.key})" d="${d}" fill="none" stroke="${m.color}" stroke-width="2.5" stroke-linejoin="round"/>`;
  svg.setAttribute("viewBox", `0 0 ${W} ${H}`);
  svg.innerHTML = out;
}

async function refresh() {
  try {
    const data = await load<Air>("/air/data");
    if (!data) return say("not configured on this host", "stale");
    const rows = data.readings;
    const limits = data.limits || {};
    const alarms = data.alarms || {};
    for (const card of cards) draw(card, data, limits[card.m.key], alarms[card.m.key]);
    const last = rows[rows.length - 1]?.t ?? null;
    const age = last === null ? Infinity : data.now - last;
    const stale = age > 5 * data.interval;
    // The alarm speaks first: it is the only thing on this page worth reading
    // from the other side of the room.
    const bad = Object.keys(alarms).filter(k => k !== "sensor");
    if (bad.length) {
      const words = bad.map(k => `${NAMES[k] || k} too ${alarms[k]}`).join(", ");
      say(words + (data.muted ? " (muted)" : ""), "alarm");
    } else {
      say(last === null
        ? (data.error ? "sensor unreachable: " + data.error : "waiting for the first reading…")
        : (stale ? `no reading since ${clock(last)}` : `updated ${clock(last)}`),
        stale ? "stale" : "");
    }
  } catch (e) {
    say("dashboard service unreachable", "stale");
  }
}

refresh();
setInterval(refresh, 30000);
window.addEventListener("resize", refresh);
