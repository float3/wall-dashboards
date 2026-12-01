import { byId, el, load, say, type Envelope } from "./common";

interface Station {
  name: string;
  frequency: string | null;
  frequencySource: string | null;
  status: string;
  title: string | null;
  error: string | null;
}

interface Output {
  label: string;
  frequency: string | null;
  present: boolean;
  stations: Station[];
}

function frequency(value: string | null, source: string | null): HTMLElement {
  const node = el("div", "frequency", value ? value + " MHz" : "");
  if (value && source === "radio-browser") node.append(el("small", "", " radio-browser"));
  return node;
}

function station(s: Station): HTMLElement {
  const row = el("div", "station");
  const idle = s.status === "restarting" || s.status === "failed" ? s.error : null;
  row.append(
    el("div", "name", s.name),
    frequency(s.frequency, s.frequencySource),
    el("div", "title", s.title || idle || " "),
    el("div", "state " + s.status, s.status));
  return row;
}

function output(o: Output): HTMLElement {
  const card = el("section", "output");
  const note = o.present ? (o.frequency ? " · " + o.frequency + " MHz" : "")
    : " · output not connected";
  card.append(el("h2", o.present ? "" : "missing", o.label + note));
  if (o.stations.length) card.append(...o.stations.map(station));
  else card.append(el("div", "empty", "nothing assigned"));
  return card;
}

function show(...nodes: Node[]) {
  byId("board").replaceChildren(...nodes);
}

// An old title looks exactly like a current one, so nothing is left on the
// board once the radio service stops answering.
function down(text: string) {
  say("", "stale");
  show(el("div", "down", text));
}

async function refresh() {
  let body;
  try {
    body = await load<Envelope<{ outputs: Output[]; error: string | null }>>("/radio/data");
    if (!body) return down("not configured on this host");
  } catch (e) {
    return down("dashboard service unreachable");
  }
  if (body.error) return down("radio service unreachable");
  if (!body.fetched) return down("waiting for the radio service…");
  if (!body.data) return down("unexpected answer from the radio service");

  const outputs = body.data.outputs;
  if (outputs.length) show(...outputs.map(output));
  else show(el("div", "empty", "no outputs and no stations"));
  say(body.data.error || "live", body.data.error ? "stale" : "");
}

refresh();
setInterval(refresh, 5000);
