// The project panel: what a site says is going on in the world (the `status` file named in the
// configuration). The map only draws it; where the numbers come from is the site's business.

/** A figure with what it measures: `{ label: "last hour", value: "3,120 blocks" }`. */
export interface Figure {
  label: string;
  value: string | number;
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
export interface Status {
  title?: string;
  summary?: string;
  /** Unix seconds. */
  updated?: number;
  progress?: { done: number; total: number; unit?: string };
  numbers?: Figure[];
  history?: History;
  subjects?: StatusSubject[];
  areas?: Area[];
  /** The surface the work is heading for. Its heights come separately (`/api/status/surface`); `version` changes when they do. */
  surface?: { world?: string; dimension?: string; x0: number; z0: number; version?: string };
}
/** A target surface: the y of the top block per column, rows going south from z0, columns east from x0; null where the project has no say. */
export interface Surface {
  world?: string;
  dimension?: string;
  x0: number;
  z0: number;
  rows: (number | null)[][];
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
function figures(list: Figure[] | undefined): HTMLElement | null {
  const shown = (list ?? []).filter((f) => f && f.label !== undefined && f.value !== undefined);
  if (!shown.length) return null;
  return el("dl", { className: "figures" }, shown.flatMap((f) => [el("dt", { className: "small muted", textContent: String(f.label) }), el("dd", { className: "numeric", textContent: typeof f.value === "number" ? whole(f.value) : String(f.value) })]));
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
export function projectPanel(status: Status | null, now: number, go: (name: string) => void): Node[] {
  if (!status) return [el("p", { textContent: "Nothing to report yet." })];
  const out: Node[] = [];
  if (status.title) out.push(el("h2", { textContent: status.title }));
  if (status.summary) out.push(el("p", { className: "muted", textContent: status.summary }));
  const s = share(status.progress);
  if (s !== null) out.push(meter(status.progress!, s));
  for (const part of [figures(status.numbers), spark(status.history)]) if (part) out.push(part);
  for (const subject of status.subjects ?? []) {
    if (!subject?.name) continue;
    const head = el("button", { type: "button", className: "who-line", title: `Show ${subject.name} on the map` }, [el("strong", { textContent: subject.name }), el("span", { className: "muted", textContent: subject.doing ?? "" })]);
    head.onclick = () => go(subject.name);
    const card = el("section", { className: "subject-status" }, [head]);
    if (subject.detail) card.append(el("p", { className: "small muted", textContent: subject.detail }));
    for (const part of [figures(subject.numbers), spark(subject.history)]) if (part) card.append(part);
    out.push(card);
  }
  if (status.updated) {
    const age = now - status.updated;
    out.push(el("p", { className: `small ${age > 300 ? "stale" : "muted"}`, textContent: age > 300 ? `These numbers stopped updating ${ago(age)}.` : `Updated ${ago(age)}.` }));
  }
  return out;
}
