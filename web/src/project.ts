import { chip, doingDetails, type Doing } from "./activity";
import { icon } from "./icons";

// The project panel: what a site says is going on in the world (the `status` file named in the
// configuration). The map only draws it; where the numbers come from is the site's business.

/** A figure with what it measures: `{ label: "last hour", value: "3,120 blocks" }`. */
export interface Figure {
  label: string;
  value: string | number;
  /** A sign beside it: dig, place, pace, wait, left, scan and the others in `icons.ts`. */
  icon?: string;
  /** What the value is made of, each as a small labelled amount. */
  parts?: { label: string; value: string | number }[];
}
/** A run of numbers over time, oldest first, drawn as a small line. */
export interface History {
  label?: string;
  values: number[];
}
export interface StatusSubject {
  name: string;
  /** What they are doing right now, in a few words. */
  doing?: string;
  /** A second line: why, or what they are waiting for. */
  detail?: string;
  numbers?: Figure[];
  history?: History;
}
/** A box on the map and how much of the work in it is done (0 to 1). */
export interface Area {
  world?: string;
  dimension?: string;
  box: [x0: number, z0: number, x1: number, z1: number];
  done?: number;
  label?: string;
}
/** The work by part, for whoever asks why one of them stands still: shut until it is opened. */
export interface Breakdown {
  /** What the parts are: "By zone". */
  label?: string;
  rows: {
    label: string;
    /** How much of this part is done, 0 to 1. */
    done?: number;
    /** What is left in it, as small labelled amounts. */
    parts?: { label: string; value: string | number }[];
    /** A line under it: why it waits, what holds it. */
    note?: string;
  }[];
}
export interface Status {
  title?: string;
  summary?: string;
  /** Unix seconds. */
  updated?: number;
  progress?: { done: number; total: number; unit?: string };
  numbers?: Figure[];
  breakdown?: Breakdown;
  history?: History;
  subjects?: StatusSubject[];
  areas?: Area[];
  /** The surface the work is heading for. Its heights come separately (`/api/status/surface`); `version` changes when they do. */
  surface?: { world?: string; dimension?: string; x0: number; z0: number; version?: string };
}
/** A target surface: the y of the ground's top block per column, rows going south from z0, columns east from x0; null where the project has no say. */
export interface Surface {
  world?: string;
  dimension?: string;
  x0: number;
  z0: number;
  rows: (number | null)[][];
  /** What the finished work looks like, if the project has a design: per column the y of the top
   * of whatever stands there (a tree's crown, a boulder, a pond's surface), where that isn't the ground. */
  tops?: (number | null)[][];
  /** Per column, which of `colours` its top is; null keeps the colour the land has now. */
  cover?: (number | null)[][];
  /** The design's colours as `#rrggbb`, at most 256. */
  colours?: string[];
}
/** `#rrggbb` as three numbers, black for anything else. */
export function rgb(colour: string): [number, number, number] {
  const m = /^#?([0-9a-f]{6})$/i.exec(colour ?? "");
  const n = m ? parseInt(m[1]!, 16) : 0;
  return [n >> 16, (n >> 8) & 255, n & 255];
}
/** A design from above as pixels, one per column, lit from the north-west like the map; clear where it has no colour. */
export function designPixels(s: Surface): { width: number; height: number; data: Uint8ClampedArray<ArrayBuffer> } | null {
  if (!s.cover || !s.colours?.length) return null;
  const [height, width] = [s.rows.length, Math.max(0, ...s.rows.map((r) => r.length))];
  if (!width || !height) return null;
  const colours = s.colours.map(rgb);
  const top = (x: number, z: number): number | null => s.tops?.[z]?.[x] ?? s.rows[z]?.[x] ?? null;
  const data = new Uint8ClampedArray(new ArrayBuffer(width * height * 4));
  for (let z = 0; z < height; z++) {
    for (let x = 0; x < width; x++) {
      const c = colours[s.cover[z]?.[x] ?? -1];
      const h = top(x, z);
      if (!c || h === null) continue;
      const slope = Math.max(-4, Math.min(4, h - (top(x - 1, z) ?? h) + (h - (top(x, z - 1) ?? h))));
      const shade = 1 + (slope > 0 ? 0.075 : 0.11) * slope;
      data.set([c[0] * shade, c[1] * shade, c[2] * shade, 255], (z * width + x) * 4);
    }
  }
  return { width, height, data };
}

const el = <K extends keyof HTMLElementTagNameMap>(tag: K, props: Partial<HTMLElementTagNameMap[K]> = {}, children: (Node | string)[] = []): HTMLElementTagNameMap[K] => {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
};
const whole = (n: number): string => Math.round(n).toLocaleString("en-US");

/** How far along, as a share of one: nothing to do counts as done, and a bad file as not started. */
export function share(p: Status["progress"]): number | null {
  if (!p || !Number.isFinite(p.done) || !Number.isFinite(p.total)) return null;
  return p.total <= 0 ? 1 : Math.min(1, Math.max(0, p.done / p.total));
}
/** "41.3%": one decimal until it is done, so slow work still visibly moves. */
export const percent = (s: number): string => (s >= 1 ? "100%" : `${(Math.floor(s * 1000) / 10).toFixed(1)}%`);

/** The points of a history as an SVG path in a `w` by `h` box, the largest value at the top. */
export function sparkPath(values: number[], w: number, h: number): string {
  const v = values.filter(Number.isFinite);
  if (v.length < 2) return "";
  const top = Math.max(...v, 1e-9);
  return v.map((y, i) => `${i ? "L" : "M"}${((i / (v.length - 1)) * w).toFixed(1)} ${(h - 1 - (Math.max(0, y) / top) * (h - 2)).toFixed(1)}`).join("");
}
function spark(history: History | undefined): HTMLElement | null {
  const d = history ? sparkPath(history.values ?? [], 120, 28) : "";
  if (!d) return null;
  const box = el("figure", { className: "spark" });
  box.innerHTML = `<svg viewBox="0 0 120 28" preserveAspectRatio="none" aria-hidden="true"><path d="${d}" /></svg>`;
  if (history?.label) box.append(el("figcaption", { className: "small muted", textContent: history.label }));
  return box;
}
/** Which of the panel's folded parts someone has opened: the panel is written again whenever its
 * numbers change, and what was open must still be open. */
const opened = new Set<string>();
function folded(name: string, details: HTMLDetailsElement): HTMLDetailsElement {
  details.open = opened.has(name);
  details.addEventListener("toggle", () => (details.open ? opened.add(name) : opened.delete(name)));
  return details;
}
function breakdown(b: Breakdown | undefined): HTMLElement | null {
  const rows = (b?.rows ?? []).filter((r) => r?.label);
  if (!rows.length) return null;
  const say = (v: string | number): string => (typeof v === "number" ? whole(v) : String(v));
  return folded("breakdown", el("details", { className: "breakdown" }, [
    el("summary", { className: "small" }, [`${b!.label ?? "By part"} `, el("span", { className: "muted numeric", textContent: String(rows.length) })]),
    el(
      "ul",
      {},
      rows.map((r) => {
        const s = typeof r.done === "number" && Number.isFinite(r.done) ? Math.min(1, Math.max(0, r.done)) : null;
        const bar = el("span", { className: "bar" });
        if (s !== null) bar.style.setProperty("--share", `${(s * 100).toFixed(2)}%`);
        const row = el("li", {}, [el("div", { className: "zone" }, [el("span", { textContent: r.label }), ...(s !== null ? [el("span", { className: "numeric muted small", textContent: percent(s) })] : [])]), ...(s !== null ? [bar] : [])]);
        const parts = (r.parts ?? []).filter((p) => p?.label !== undefined);
        if (parts.length) row.append(el("div", { className: "parts" }, parts.map((p) => el("span", { className: "tag" }, [`${p.label} `, el("b", { className: "numeric", textContent: say(p.value) })]))));
        if (r.note) row.append(el("p", { className: "small muted", textContent: r.note }));
        return row;
      }),
    ),
  ]));
}
function figures(list: Figure[] | undefined): HTMLElement | null {
  const shown = (list ?? []).filter((f) => f && f.label !== undefined && f.value !== undefined);
  if (!shown.length) return null;
  const say = (v: string | number): string => (typeof v === "number" ? whole(v) : String(v));
  // each a tile: the amount large, what it is small under it, a sign instead of more words
  return el(
    "dl",
    { className: "figures" },
    shown.map((f) => {
      const tile = el("div", { className: f.parts?.length ? "stat wide" : "stat" }, [...(f.icon ? [icon(f.icon)] : []), el("dd", { className: "numeric", textContent: say(f.value) }), el("dt", { className: "small muted", textContent: String(f.label) })]);
      if (f.parts?.length) tile.append(el("dd", { className: "parts" }, f.parts.filter((p) => p?.label !== undefined).map((p) => el("span", { className: "tag" }, [`${p.label} `, el("b", { className: "numeric", textContent: say(p.value) })]))));
      return tile;
    }),
  );
}
/** The bar and its two ends: how much is done, and of how much. */
export function meter(p: NonNullable<Status["progress"]>, s: number): HTMLElement {
  const unit = p.unit ? ` ${p.unit}` : "";
  const bar = el("div", { className: "bar", role: "progressbar", ariaValueMin: "0", ariaValueMax: "100", ariaValueNow: String(Math.floor(s * 100)) });
  bar.style.setProperty("--share", `${(s * 100).toFixed(2)}%`);
  return el("div", { className: "progress" }, [
    el("p", { className: "amount" }, [el("strong", { className: "numeric", textContent: percent(s) }), el("span", { className: "small muted numeric", textContent: `${whole(p.done)} of ${whole(p.total)}${unit}` })]),
    bar,
  ]);
}
const ago = (seconds: number): string => (seconds < 90 ? "just now" : seconds < 5400 ? `${Math.round(seconds / 60)} min ago` : `${Math.round(seconds / 3600)} h ago`);

/** The panel's contents. `go` is called with a subject's name when its row is pressed. */
export function projectPanel(status: Status | null, now: number, go: (name: string) => void, doing: Doing[] = []): Node[] {
  if (!status && !doing.length) return [el("p", { textContent: "Nothing to report yet." })];
  const out: Node[] = [];
  const acts = new Map(doing.map((d) => [d.name.toLowerCase(), d]));
  status ??= {};
  if (status.title) out.push(el("h2", { textContent: status.title }));
  const s = share(status.progress);
  if (s !== null) out.push(meter(status.progress!, s));
  for (const part of [figures(status.numbers), breakdown(status.breakdown), spark(status.history)]) if (part) out.push(part);
  for (const subject of status.subjects ?? []) {
    if (!subject?.name) continue;
    // what it is doing this second, when the site says so; else what the report said
    const act = acts.get(subject.name.toLowerCase());
    acts.delete(subject.name.toLowerCase());
    const head = el("button", { type: "button", className: "who-line", title: `Show ${subject.name} on the map` }, [el("strong", { textContent: subject.name }), act ? chip(act) : el("span", { className: "muted", textContent: subject.doing ?? "" })]);
    head.onclick = () => go(subject.name);
    const card = el("section", { className: "subject-status" }, [head]);
    if (act) card.append(...doingDetails(act));
    else if (subject.detail) card.append(el("p", { className: "small muted", textContent: subject.detail }));
    for (const part of [figures(subject.numbers), spark(subject.history)]) if (part) card.append(part);
    out.push(card);
  }
  // subjects the project's report doesn't name
  for (const act of acts.values()) {
    const head = el("button", { type: "button", className: "who-line", title: `Show ${act.name} on the map` }, [el("strong", { textContent: act.name }), chip(act)]);
    head.onclick = () => go(act.name);
    out.push(el("section", { className: "subject-status" }, [head, ...doingDetails(act)]));
  }
  // how it is counted is there for whoever asks, not in the way of the numbers
  if (status.summary) out.push(folded("about", el("details", { className: "about small muted" }, [el("summary", { textContent: "How this is counted" }), el("p", { textContent: status.summary })])));
  if (status.updated) {
    const age = now - status.updated;
    out.push(el("p", { className: `small ${age > 300 ? "stale" : "muted"}`, textContent: age > 300 ? `These numbers stopped updating ${ago(age)}.` : `Updated ${ago(age)}.` }));
  }
  return out;
}
