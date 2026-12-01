import { byId, clock as hours, escape, load, say, type Envelope } from "./common";

interface Departure {
  line: string | null;
  destination: string | null;
  type: string | null;
  at: number | null;
  delay: number | null;
  cancelled: boolean;
}

interface Stop {
  name: string;
  walkMinutes?: number;
  departures?: Departure[];
}

const TYPE: Record<string, string> = { UBAHN: "U", SBAHN: "S", TRAM: "T", BUS: "B", REGIONAL_BUS: "B" };

function minutesUntil(ms: number, now: number): number {
  return Math.round((ms - now) / 60000);
}

const clock = (ms: number) => hours(new Date(ms));

// MVG's answer is text, not markup, so every string of it is escaped.
function row(dep: Departure, now: number, walk: number): string {
  const delayed = dep.delay ?? 0;
  const mins = dep.at ? minutesUntil(dep.at, now) : null;
  const classes = ["dep"];
  if (dep.cancelled) classes.push("cancelled", "gone");
  else if (mins !== null && mins < walk) classes.push("gone");
  if (delayed > 0) classes.push("late");
  // Past an hour a minute count stops being useful — "344 min" is a clock time
  // written badly — and MVG does return the last service of the night.
  const when = dep.cancelled ? "cancelled"
    : mins === null || dep.at === null ? "–"
    : mins <= 0 ? "now"
    : mins > 60 ? clock(dep.at)
    : mins + "<small> min</small>";
  const delay = delayed > 0 ? `<small> +${delayed}</small>` : "";
  const type = (dep.type || "").toUpperCase();
  const label = dep.line || TYPE[type] || "?";
  return `<div class="${classes.join(" ")}">
    <div class="line ${escape(type)}">${escape(label)}</div>
    <div class="dest">${escape(dep.destination || "")}</div>
    <div class="when">${when}${delay}</div>
  </div>`;
}

function draw(stops: Stop[], now: number) {
  byId("board").innerHTML = stops.map(stop => {
    const walk = stop.walkMinutes || 0;
    const rows = (stop.departures || []).map(d => row(d, now, walk)).join("")
      || '<div class="empty">no departures listed</div>';
    return `<section class="stop">
      <h2>${escape(stop.name)}</h2>
      <div class="walk">${walk > 0 ? walk + " min walk" : "&nbsp;"}</div>
      <div class="rows">${rows}</div>
    </section>`;
  }).join("");
}

async function refresh() {
  try {
    const body = await load<Envelope<{ stops?: Stop[] }>>("/transit/data");
    if (!body) return say("not configured on this host", "stale");
    const stops = body.data && body.data.stops;
    if (!stops || !stops.length) {
      say(body.error ? "MVG unreachable: " + body.error : "waiting for departures…", "stale");
      return;
    }
    // Count from the moment the answer was fetched, not from when this page
    // happens to redraw, or a cached answer silently ages into the past.
    draw(stops, Date.now());
    const stale = body.age > 3 * body.interval;
    say(body.error ? "some stops failing: " + body.error
      : stale ? `${Math.round(body.age / 60)} min old` : "live", stale ? "stale" : "");
  } catch (e) {
    say("dashboard service unreachable", "stale");
  }
}

refresh();
// Redraw every ten seconds: the numbers are minutes, and a board that is a
// minute out is worse than useless to someone deciding whether to run.
setInterval(refresh, 10000);
window.addEventListener("resize", refresh);
