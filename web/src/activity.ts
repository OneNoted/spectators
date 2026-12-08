// What the subjects are doing right now (the `activity` file named in the configuration): the
// route each one follows, where it is heading, the area it works in, where it has just been, its
// state and its last actions. The map draws it; what the words are is the site's business.

import { icon, itemPicture, plain } from "./icons";

/** How a step of a route is taken. */
export type StepKind = "walk" | "jump" | "drop" | "dig" | "place" | "swim" | "climb";
/** What kind of state it is, for its colour: working, on the way, waiting, in trouble, or nothing. */
export type Tone = "work" | "move" | "wait" | "danger" | "idle";
export interface Doing {
  /** The feed's name. */
  name: string;
  world?: string;
  dimension?: string;
  /** A word or two: "digging", "walking to work". */
  state?: string;
  tone?: Tone;
  /** Why, when that isn't obvious: what it waits for, what went wrong. */
  reason?: string;
  /** The item in its hand, as the game names it. */
  holding?: string;
  /** Where it is heading, once that is known. */
  target?: [number, number, number];
  /** The cells of the route it follows, in order, each with how the step there is taken. */
  route?: [number, number, number, StepKind?][];
  /** Which cell of `route` it is on. */
  at?: number;
  /** The box it works in: `[x0, z0, x1, z1]`, both corners included. */
  area?: [number, number, number, number];
  /** Where it has just been, oldest first. */
  trail?: [number, number, number][];
  /** What it carries, the most of first: shown as pictures where the site has them. */
  bag?: { item: string; count?: number }[];
  /** The last things it did, newest first. `kind` picks the sign beside it: dig, place, walk, eat, fight, store, craft, wait. */
  recent?: { text: string; seconds?: number; ok?: boolean; kind?: string }[];
}
export interface Activity {
  /** Unix seconds. */
  updated?: number;
  subjects?: Doing[];
}

/** Which of the marks' colours a step is drawn in: digging and placing stand out from walking. */
export const STEP_COLOUR: Record<StepKind, "paper" | "player" | "monster" | "chest" | "subject" | "thing"> = {
  walk: "paper",
  jump: "player",
  climb: "player",
  dig: "monster",
  place: "chest",
  swim: "subject",
  drop: "thing",
};
/** A line to draw over the land, already placed on the screen. */
export interface Stroke {
  points: [number, number][];
  colour: "paper" | "player" | "monster" | "chest" | "subject" | "thing";
  width: number;
  alpha: number;
  dash?: number[];
  /** Close the line into a shape and tint it. */
  fill?: number;
  /** A ring at its last point: where it ends. */
  ring?: boolean;
}

/** How far from its route a subject may stand before the route is taken for one it no longer follows. */
export const OFF_ROUTE = 6;
/** How many cells past the one the file names are searched for the subject. */
const LOOK_AHEAD = 80;
/** Which cell of its route a subject standing at `here` is on, or -1 when it is on none of them:
 * the file is a moment old and the subject has moved since, so where it stands decides, not `at`. */
export function onRoute(d: Doing, here: [number, number, number]): number {
  const route = d.route ?? [];
  const from = Math.max(0, Math.min(route.length - 1, d.at ?? 0));
  let best = -1;
  let least = OFF_ROUTE;
  // from a few cells back: the cell the file names may be ahead of the subject as well as behind it
  for (let i = Math.max(0, from - 8); i < Math.min(route.length, from + LOOK_AHEAD); i++) {
    const [x, y, z] = route[i]!;
    const far = Math.hypot(x + 0.5 - here[0], (y - here[1]) / 2, z + 0.5 - here[2]);
    // the later of two cells as near: a route that doubles back is followed forward
    if (far <= least) [best, least] = [i, far];
  }
  return best;
}

/** Whether a subject standing at `here` is away from the area it works in (by more than a step or two). */
export function away(d: Doing, here: [number, number, number]): boolean {
  if (d.area?.length !== 4) return false;
  const [x0, z0, x1, z1] = [Math.min(d.area[0], d.area[2]), Math.min(d.area[1], d.area[3]), Math.max(d.area[0], d.area[2]) + 1, Math.max(d.area[1], d.area[3]) + 1];
  return Math.max(x0 - here[0], here[0] - x1, z0 - here[2], here[2] - z1) > 2;
}

/** One subject's route, target, area and trail as lines. `place` puts a world point on the screen,
 * or says it can't be (behind the eye). Runs of the same kind of step are one line. `here` is where
 * the subject is shown right now: the route is drawn from there on and the trail up to there, so
 * neither says anything the marker doesn't. Without it the file's own word is taken. */
export function strokes(d: Doing, place: (x: number, y: number, z: number) => [number, number] | null, ground: (x: number, z: number) => number, here?: [number, number, number] | null): Stroke[] {
  const out: Stroke[] = [];
  const line = (cells: [number, number, number][], rest: Omit<Stroke, "points">): void => {
    let points: [number, number][] = [];
    const end = (): void => {
      if (points.length > 1 || (rest.ring && points.length)) out.push({ points, ...rest });
      points = [];
    };
    for (const [x, y, z] of cells) {
      const at = place(x, y, z);
      if (at) points.push(at);
      else end();
    }
    end();
  };
  if (d.area?.length === 4) {
    const [x0, z0, x1, z1] = [Math.min(d.area[0], d.area[2]), Math.min(d.area[1], d.area[3]), Math.max(d.area[0], d.area[2]) + 1, Math.max(d.area[1], d.area[3]) + 1];
    // the box follows the ground it lies on, a point every few blocks
    const edge: [number, number, number][] = [];
    const walk = (ax: number, az: number, bx: number, bz: number): void => {
      const n = Math.max(1, Math.ceil(Math.hypot(bx - ax, bz - az) / 4));
      for (let i = 0; i < n; i++) edge.push([ax + ((bx - ax) * i) / n, 0, az + ((bz - az) * i) / n]);
    };
    walk(x0, z0, x1, z0);
    walk(x1, z0, x1, z1);
    walk(x1, z1, x0, z1);
    walk(x0, z1, x0, z0);
    edge.push([x0, 0, z0]);
    // its work, but not where it is right now: the box is still shown, fainter and empty
    const gone = !!here && away(d, here);
    line(edge.map(([x, , z]) => [x, ground(x, z) + 1.1, z]), gone ? { colour: "subject", width: 1.5, alpha: 0.4, dash: [2, 7] } : { colour: "subject", width: 1.5, alpha: 0.9, dash: [6, 4], fill: 0.07 });
  }
  const mid = ([x, y, z]: [number, number, number, ...unknown[]]): [number, number, number] => [x + 0.5, y + 0.2, z + 0.5];
  const feet = here ? ([here[0], here[1] + 0.2, here[2]] as [number, number, number]) : null;
  if (d.trail?.length) line([...d.trail.map((p): [number, number, number] => [p[0], p[1] + 0.2, p[2]]), ...(feet ? [feet] : [])], { colour: "paper", width: 2, alpha: 0.4 });
  const cell = here ? onRoute(d, here) : Math.max(0, Math.min((d.route?.length ?? 0) - 1, d.at ?? 0));
  // off its route, it follows another by now: nothing is better than the old one
  const route = cell < 0 ? [] : (d.route ?? []);
  const from = Math.max(0, cell);
  // what is still ahead, a line per run of steps of one kind; each run starts where the last ended
  for (let i = from; i < route.length - 1; ) {
    const kind = route[i + 1]![3] ?? "walk";
    let j = i + 1;
    while (j < route.length - 1 && (route[j + 1]![3] ?? "walk") === kind) j++;
    const run = route.slice(i, j + 1).map(mid);
    // the first run starts at the subject itself, not at the middle of the cell it is in
    if (i === from && feet) run[0] = feet;
    line(run, { colour: STEP_COLOUR[kind] ?? "paper", width: 3, alpha: 0.95 });
    i = j;
  }
  // only a target that was named: a route may be planned a stretch at a time, and its end is then not where it is going
  if (d.target?.length === 3) line([mid(d.target)], { colour: "subject", width: 2, alpha: 1, ring: true });
  return out;
}

const el = <K extends keyof HTMLElementTagNameMap>(tag: K, props: Partial<HTMLElementTagNameMap[K]> = {}, children: (Node | string)[] = []): HTMLElementTagNameMap[K] => {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
};
const took = (seconds: number): string => (seconds < 90 ? `${Math.round(seconds)} s` : seconds < 5400 ? `${Math.round(seconds / 60)} min` : `${(seconds / 3600).toFixed(1)} h`);

/** The state as a small coloured mark with its word. */
export function chip(d: Doing): HTMLElement {
  const c = el("span", { className: "chip", textContent: d.state ?? "idle" });
  c.dataset.tone = d.tone ?? "idle";
  if (d.reason) c.title = d.reason;
  return c;
}
/** What is said about one subject besides its chip: why, what it holds, what the route ahead takes, and what it last did. */
export function doingDetails(d: Doing): Node[] {
  const out: Node[] = [];
  if (d.reason) out.push(el("p", { className: "small muted", textContent: d.reason }));
  const facts: (Node | string)[] = [];
  if (d.holding) {
    const picture = itemPicture(d.holding);
    facts.push(el("span", { className: "held", title: `Holding ${plain(d.holding)}` }, picture ? [icon("hand"), picture, plain(d.holding)] : [icon("hand"), plain(d.holding)]));
  }
  const ahead = (d.route ?? []).slice((d.at ?? 0) + 1);
  if (ahead.length) {
    const counts = new Map<string, number>();
    for (const step of ahead) counts.set(step[3] ?? "walk", (counts.get(step[3] ?? "walk") ?? 0) + 1);
    const odd = [...counts].filter(([kind]) => kind !== "walk").map(([kind, n]) => `${n} ${kind}`);
    facts.push(el("span", { className: "held", title: "Steps of the route still to go" }, [icon("walk"), `${ahead.length}${odd.length ? ` (${odd.join(", ")})` : ""}`]));
  }
  if (facts.length) out.push(el("p", { className: "small facts" }, facts));
  // the bag as pictures, where there are pictures: a glance says what it is full of
  const bag = (d.bag ?? []).flatMap((b) => {
    const picture = b?.item ? itemPicture(b.item) : null;
    if (!picture) return [];
    picture.title = `${b.count ?? 1} ${plain(b.item)}`;
    return [el("span", { className: "stack" }, [picture, el("small", { className: "numeric", textContent: b.count && b.count > 1 ? (b.count >= 1000 ? `${Math.round(b.count / 100) / 10}k` : String(b.count)) : "" })])];
  });
  if (bag.length) out.push(el("p", { className: "bag" }, bag.slice(0, 12)));
  if (d.recent?.length) {
    out.push(
      el(
        "ol",
        { className: "recent small" },
        d.recent.slice(0, 6).map((r) => {
          const row = el("li", {}, [icon(r.kind), el("span", { textContent: r.text }), el("span", { className: "numeric muted", textContent: r.seconds === undefined ? "" : took(r.seconds) })]);
          if (r.ok === false) row.dataset.failed = "";
          return row;
        }),
      ),
    );
  }
  return out;
}
/** What of an activity is words: when this changes the panel is written again, and not when someone only took a step. */
export const wording = (a: Activity | null): string => JSON.stringify((a?.subjects ?? []).map((d) => [d.name, d.state, d.tone, d.reason, d.holding, d.recent, d.bag, Math.ceil(((d.route?.length ?? 0) - (d.at ?? 0)) / 10)]));
