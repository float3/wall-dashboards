import { byId, clock, el, load, say, type Envelope } from "./common";

interface Raw {
  kind: "time" | "days";
  start: number;
  end: number;
  title: string | null;
  location: string | null;
  cancelled: boolean;
}

interface Event extends Raw {
  from: Date;
  to: Date;
}

const board = byId("board");

// Whole days are sent as midnight UTC and mean that date wherever the wall is.
function moment(event: Raw, which: "start" | "end"): Date {
  const at = new Date(event[which] * 1000);
  return event.kind === "days"
    ? new Date(at.getUTCFullYear(), at.getUTCMonth(), at.getUTCDate()) : at;
}

const midnight = (at: Date, days = 0) =>
  new Date(at.getFullYear(), at.getMonth(), at.getDate() + days);
const dated = (at: Date) =>
  at.toLocaleDateString("en-GB", { day: "numeric", month: "short" });

function dateLabel(day: Date, today: Date): HTMLElement {
  const ahead = Math.round((+day - +today) / 86400000);
  const node = el("div", "date", ahead === 0 ? "Today" : ahead === 1 ? "Tomorrow"
    : day.toLocaleDateString("en-GB", { weekday: "long" }));
  node.append(el("small", "", dated(day)));
  return node;
}

function hours(event: Event, day: Date): string {
  const { from, to } = event;
  // Some feeds write whole days as times, from midnight to midnight.
  const whole = to > from && +from === +midnight(from) && +to === +midnight(to);
  if (event.kind === "days" || whole) {
    const last = midnight(to, -1);
    return last > day ? "until " + dated(last) : "all day";
  }
  if (from < day) return to < midnight(day, 1) ? "until " + clock(to) : "until " + dated(to);
  if (+to === +from) return clock(from);
  // An evening may end after midnight; anything longer gets its date.
  return +to - +from < 86400000 ? clock(from) + "–" + clock(to) : clock(from) + " →";
}

function row(event: Event, day: Date, now: Date): HTMLElement {
  const title = event.title || "Untitled";
  const cancelled = event.cancelled || /\[cancell?ed\]|^cancell?ed:/i.test(title);
  const node = el("div", "event" + (cancelled ? " cancelled" : event.from <= now ? " on" : ""));
  node.append(el("div", "time", hours(event, day)), el("div", "title", title));
  if (event.location) node.append(el("div", "place", event.location));
  return node;
}

/// Whole days are added until the board is full; a half-shown one would hide
/// its later events.
function draw(events: Raw[], now: Date) {
  const today = midnight(now);
  const days = new Map<number, Event[]>();
  for (const raw of events) {
    const event = { ...raw, from: moment(raw, "start"), to: moment(raw, "end") };
    const over = +event.to > +event.from ? event.to <= now : event.from < now;
    if (over) continue;
    const day = +(event.from < today ? today : midnight(event.from));
    days.set(day, [...(days.get(day) || []), event]);
  }

  board.replaceChildren();
  const ordered = [...days].sort(([a], [b]) => a - b);
  if (!ordered.length) board.append(el("div", "say", "nothing coming up"));
  for (const [at, list] of ordered) {
    const day = new Date(at);
    const card = el("section", "day" + (at === +today ? " today" : ""));
    const rows = el("div", "");
    rows.append(...list.map(event => row(event, day, now)));
    card.append(dateLabel(day, today), rows);
    board.append(card);
    if (board.scrollHeight > board.clientHeight && board.children.length > 1) {
      card.remove();
      break;
    }
  }
}

function blank(text: string) {
  say("", "stale");
  board.replaceChildren(el("div", "say", text));
}

async function refresh() {
  let body;
  try {
    body = await load<Envelope<{ name: string; events: Raw[]; skipped: number }>>("/calendar/data");
    if (!body) return blank("not configured on this host");
  } catch (e) {
    return say("dashboard service unreachable", "stale");
  }
  if (!body.data) return blank(body.error ? "calendar unreachable" : "waiting for the calendar…");

  byId("name").textContent = body.data.name;
  draw(body.data.events, new Date(body.now * 1000));

  // The last answer stays up: a calendar that is an hour old is still right.
  const minutes = Math.round(body.age / 60);
  const missing = body.data.skipped ? ` · ${body.data.skipped} not shown` : "";
  say((body.error ? `unreachable, ${minutes} min old` : `updated ${minutes} min ago`) + missing,
    body.error ? "stale" : "");
}

// How many days fit depends on the size.
addEventListener("resize", refresh);
refresh();
setInterval(refresh, 30000);
