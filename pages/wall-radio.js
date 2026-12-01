"use strict";

// Names and titles come from strangers' streams, so they only ever reach the
// page as text nodes.
const $ = id => document.getElementById(id);
const form = $("form");
// The station in the form; null while it adds a new one.
let editing = null;
// The last state drawn. Redrawing only on a change keeps the focus, and a half
// typed frequency, where they are.
let drawn = "";

function el(tag, cls, ...content) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  node.append(...content.filter(c => c != null));
  return node;
}

function button(text, cls, action) {
  const node = el("button", cls, text);
  node.type = "button";
  node.addEventListener("click", action);
  return node;
}

function fill(id, nodes, empty) {
  $(id).replaceChildren(...(nodes.length ? nodes : [el("p", "muted", empty)]));
}

// Returns whether it worked.
async function call(path, body) {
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
    if (body !== undefined) $("error").textContent = e.message;
    else $("status").textContent = "radio service unreachable";
    return false;
  }
}

function edit(station) {
  editing = station ? station.id : null;
  $("form-title").textContent = station ? "Edit " + station.name : "Add a station";
  $("cancel").hidden = !station;
  form.reset();
  if (!station) return;
  form.elements.url.value = station.url;
  form.elements.name.value = station.ownName || "";
  form.elements.frequency.value = station.ownFrequency || "";
  choose(station.output || "");
  form.elements.enabled.checked = station.enabled;
  $("form-title").scrollIntoView();
}

// An output that is not plugged in must still survive an edit.
function choose(name) {
  const select = form.elements.output;
  if (![...select.options].some(o => o.value === name)) {
    select.append(new Option(name + " (not connected)", name));
  }
  select.value = name;
}

function station(s, outputs) {
  const output = outputs.find(o => o.name === s.output);
  const place = s.output ? (output ? output.label : s.output + " (not connected)") : "default output";
  const source = { output: "set on the output", "radio-browser": "from radio-browser" }[s.frequencySource];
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

function tuner(o) {
  const input = el("input");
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

function recent(r) {
  return el("div", "card",
    el("div", "head", el("strong", "", r.name || r.url), el("span", "muted", r.output || "default output")),
    r.name && el("p", "muted", r.url),
    el("div", "actions", button("Play", "", () =>
      call("/api/station", { url: r.url, name: r.name, output: r.output, enabled: true }))));
}

function draw(text) {
  const state = JSON.parse(text);
  const missing = ["mpv", "pactl"].filter(tool => !state[tool]).map(tool => tool + " is missing");
  $("status").textContent = [...missing, state.outputError].filter(Boolean).join(" · ")
    || state.outputs.length + " outputs";
  if (text === drawn) return;
  drawn = text;

  const select = form.elements.output;
  const chosen = select.value;
  select.replaceChildren(new Option("Default output", ""),
    ...state.outputs.map(o => new Option(o.label, o.name)));
  choose(chosen);

  fill("stations", state.stations.map(s => station(s, state.outputs)), "No stations yet.");
  // Not while someone is typing in one.
  if (!$("outputs").contains(document.activeElement)
      || document.activeElement.tagName !== "INPUT") {
    fill("outputs", state.outputs.map(tuner), "No outputs found.");
  }
  fill("recent", state.recent.map(recent), "Nothing played yet.");
}

form.addEventListener("submit", async event => {
  event.preventDefault();
  const f = form.elements;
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
