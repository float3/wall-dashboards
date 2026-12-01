import { byId as $, el, find } from "./common";

interface Station {
  id: string;
  name: string;
  ownName: string | null;
  url: string;
  output: string | null;
  frequency: string | null;
  ownFrequency: string | null;
  frequencySource: string | null;
  enabled: boolean;
  declared: boolean;
  runtime: { status: string; title: string | null; restarts: number; lastError: string | null };
}

interface Output {
  name: string;
  label: string;
  state: string;
  frequency: string | null;
}

interface Recent {
  url: string;
  name: string | null;
  output: string | null;
}

interface State {
  mpv: boolean;
  pactl: boolean;
  outputs: Output[];
  outputError: string | null;
  stations: Station[];
  recent: Recent[];
}

const form = $("form") as HTMLFormElement;
const input = (name: string) => find<HTMLInputElement>(form, `input[name="${name}"]`);
const fields = {
  url: input("url"),
  name: input("name"),
  frequency: input("frequency"),
  enabled: input("enabled"),
  output: find<HTMLSelectElement>(form, 'select[name="output"]'),
};
// The station in the form; null while it adds a new one.
let editing: string | null = null;
// The last state drawn. Redrawing only on a change keeps the focus, and a half
// typed frequency, where they are.
let drawn = "";

function button(text: string, cls: string, action: () => void): HTMLButtonElement {
  const node = el("button", cls, text);
  node.type = "button";
  node.addEventListener("click", action);
  return node;
}

function fill(id: string, nodes: Node[], empty: string) {
  $(id).replaceChildren(...(nodes.length ? nodes : [el("p", "muted", empty)]));
}

// Returns whether it worked.
async function call(path: string, body?: object): Promise<boolean> {
  try {
    const res = await fetch(path, body === undefined ? { cache: "no-store" } : {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    const text = await res.text();
    if (!res.ok) throw new Error(text.trim());
    draw(text);
    if (body !== undefined) $("error").textContent = "";
    return true;
  } catch (e) {
    if (body !== undefined) $("error").textContent = e instanceof Error ? e.message : String(e);
    else $("status").textContent = "radio service unreachable";
    return false;
  }
}

function edit(station: Station | null) {
  editing = station ? station.id : null;
  $("form-title").textContent = station ? "Edit " + station.name : "Add a station";
  $("cancel").hidden = !station;
  form.reset();
  if (!station) return;
  fields.url.value = station.url;
  fields.name.value = station.ownName || "";
  fields.frequency.value = station.ownFrequency || "";
  choose(station.output || "");
  fields.enabled.checked = station.enabled;
  $("form-title").scrollIntoView();
}

// An output that is not plugged in must still survive an edit.
function choose(name: string) {
  const select = fields.output;
  if (![...select.options].some(o => o.value === name)) {
    select.append(new Option(name + " (not connected)", name));
  }
  select.value = name;
}

function station(s: Station, outputs: Output[]): HTMLElement {
  const output = outputs.find(o => o.name === s.output);
  const place = s.output ? (output ? output.label : s.output + " (not connected)") : "default output";
  const source = s.frequencySource === "output" ? "set on the output"
    : s.frequencySource === "radio-browser" ? "from radio-browser" : null;
  const r = s.runtime;
  const actions = el("div", "actions",
    button(s.enabled ? "Stop" : "Play", s.enabled ? "plain" : "",
      () => call("/api/enable", { id: s.id, enabled: !s.enabled })));
  if (!s.declared) {
    actions.append(
      button("Edit", "plain", () => edit(s)),
      button("Delete", "danger", () => {
        if (!confirm("Delete " + s.name + "?")) return;
        if (editing === s.id) edit(null);
        call("/api/delete", { id: s.id });
      }));
  }
  return el("div", "card",
    el("div", "head", el("strong", "", s.name), el("span", r.status, r.status)),
    r.title && el("p", "", r.title),
    el("p", "muted", place + (s.frequency ? " · " + s.frequency + " MHz" : "")
      + (source ? " (" + source + ")" : "") + (s.declared ? " · declared in the configuration" : "")),
    el("p", "muted", s.url),
    r.restarts > 0 || r.lastError
      ? el("p", "muted", "restarts: " + r.restarts + (r.lastError ? " · last error: " + r.lastError : ""))
      : null,
    actions);
}

function tuner(o: Output): HTMLElement {
  const input = el("input", "");
  Object.assign(input, { type: "number", min: "87.5", max: "108", step: "0.01",
    value: o.frequency || "", placeholder: "none" });
  const save = el("button", "", "Save");
  const node = el("form", "", el("label", "", "Transmitter frequency, MHz", input),
    el("div", "actions", save));
  node.addEventListener("submit", event => {
    event.preventDefault();
    call("/api/output", { output: o.name, frequency: input.value || null });
  });
  return el("div", "card",
    el("div", "head", el("strong", "", o.label), el("span", "muted", o.state)),
    el("p", "muted", o.name), node);
}

function recent(r: Recent): HTMLElement {
  return el("div", "card",
    el("div", "head", el("strong", "", r.name || r.url), el("span", "muted", r.output || "default output")),
    r.name && el("p", "muted", r.url),
    el("div", "actions", button("Play", "", () =>
      call("/api/station", { url: r.url, name: r.name, output: r.output, enabled: true }))));
}

function draw(text: string) {
  const state = JSON.parse(text) as State;
  const missing = (["mpv", "pactl"] as const).filter(tool => !state[tool]).map(tool => tool + " is missing");
  $("status").textContent = [...missing, state.outputError].filter(Boolean).join(" · ")
    || state.outputs.length + " outputs";
  if (text === drawn) return;
  drawn = text;

  const select = fields.output;
  const chosen = select.value;
  select.replaceChildren(new Option("Default output", ""),
    ...state.outputs.map(o => new Option(o.label, o.name)));
  choose(chosen);

  fill("stations", state.stations.map(s => station(s, state.outputs)), "No stations yet.");
  // Not while someone is typing in one.
  if (!$("outputs").contains(document.activeElement)
      || document.activeElement?.tagName !== "INPUT") {
    fill("outputs", state.outputs.map(tuner), "No outputs found.");
  }
  fill("recent", state.recent.map(recent), "Nothing played yet.");
}

form.addEventListener("submit", async event => {
  event.preventDefault();
  const f = fields;
  const saved = await call("/api/station", {
    id: editing,
    url: f.url.value,
    name: f.name.value || null,
    frequency: f.frequency.value || null,
    output: f.output.value || null,
    enabled: f.enabled.checked,
  });
  if (saved) edit(null);
});
$("cancel").addEventListener("click", () => edit(null));

call("/api/state");
setInterval(() => call("/api/state"), 5000);
