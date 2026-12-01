// What every panel's script shares.

type Content = string | Node | null | undefined | false | "";

/// Text stays text: names, titles and places come from strangers, so they only
/// ever reach a page as text nodes.
export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K, cls: string, ...content: Content[]): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  node.append(...content.filter(c => c != null && c !== false) as (string | Node)[]);
  return node;
}

/// For the pages that build markup from strings.
export function escape(text: string): string {
  return text.replace(/[&<>"']/g, c => `&#${c.charCodeAt(0)};`);
}

export function byId(id: string): HTMLElement {
  const node = document.getElementById(id);
  if (!node) throw new Error(`no #${id} on this page`);
  return node;
}

export function find<E extends Element>(root: ParentNode, selector: string): E {
  const node = root.querySelector<E>(selector);
  if (!node) throw new Error(`no ${selector} on this page`);
  return node;
}

/// "09:05", on the wall's own clock.
export function clock(at: Date): string {
  return String(at.getHours()).padStart(2, "0") + ":" + String(at.getMinutes()).padStart(2, "0");
}

/// The line in the header.
export function say(text: string, cls: "" | "stale" | "alarm" = ""): void {
  const status = byId("status");
  status.className = "status" + (cls ? " " + cls : "");
  status.textContent = text;
}

/// What a panel fed by a cached upstream answers.
export interface Envelope<T> {
  now: number;
  interval: number;
  fetched: number;
  age: number;
  error: string | null;
  data: T | null;
}

/// The panel's own data, or null if this host has no such panel.
export async function load<T>(path: string): Promise<T | null> {
  const res = await fetch(path, { cache: "no-store" });
  return res.status === 404 ? null : await res.json() as T;
}
