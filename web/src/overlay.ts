// Everything drawn on top of the terrain: grids, structures, markers, and who and what is there now.

import type { Cell, Grid, Marker, Stored, Structure, Subject } from "./api";
import { age, bounds, toScreen, type Camera, type Size } from "./camera";
import type { Entity, EntityClass } from "./entities";
import type { Stroke } from "./activity";
import type { Area } from "./project";
import { gather } from "./gather";
import { mobSkin } from "./mobs";

/** Glyphs in a 16x16 box, drawn on a dark seal in the colour of where the structure belongs. */
const GLYPHS: Record<string, string> = {
  village: "M3 8.2 8 3.6l5 4.6M4.6 7.4V12.4h6.8V7.4M7 12.4V9.6h2v2.8",
  library: "M8 5.2C6.6 4.2 4.8 4 3 4.4v7c1.8-.4 3.6-.2 5 .8 1.4-1 3.2-1.2 5-.8v-7c-1.8-.4-3.6-.2-5 .8zM8 5.2v7",
  stronghold: "M2.4 8c1.6-2.6 3.4-3.8 5.6-3.8S12 5.4 13.6 8c-1.6 2.6-3.4 3.8-5.6 3.8S4 10.600 2.4 8zM8 6.2a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6z",
  trial_chamber: "M5 3.4h6v2.4L9.4 8l1.6 2.2v2.4H5v-2.400L6.600 8 5 5.800z",
  ancient_city: "M3.400 12.6V6.2a4.6 4.6 0 0 1 9.2 0v6.4M6 12.6V6.600a2 2 0 0 1 4 0v6",
  dungeon: "M4 4h8v8H4zM6.700 4v8M9.300 4v8",
  mineshaft: "M3.400 6.200C6 3.400 10 3.400 12.600 6.200M8 4.200V12.800",
  fortress: "M4 12.600V4h1.800v1.600h1.400V4h1.600v1.600h1.400V4H12v8.600z",
  bastion: "M3.600 12.600V6.200L8 3.400l4.400 2.800v6.400zM6.400 12.600V9h3.200v3.600",
  geode: "M8 3 12.400 6.400 10.800 12.200H5.200L3.600 6.400zM3.600 6.400h8.800M8 3 6.400 6.400 8 12.200 9.600 6.400z",
  portal: "M4.600 3.200h6.800v9.600H4.600zM6.800 5.200h2.400v5.600H6.800z",
  ruined_portal: "M4.600 12.800V5.200M4.600 3.200h4.200M11.400 6.600v6.200H7.600M9.600 3.200l1.800 1.600",
  monument: "M2.800 12.400h10.400M4.200 12.400 8 3.600l3.800 8.800M6.200 9.200h3.600",
  end_city: "M6.400 12.800V6.800H5V4.400h6v2.400H9.600v6M8 4.400V2.800",
  end_gateway: "M8 2.800 9.400 6.600 13.200 8 9.400 9.400 8 13.200 6.600 9.400 2.800 8 6.600 6.600z",
  base: "M5 13V3.200M5 3.800h6.400L9.800 6.200l1.600 2.400H5",
};
const FALLBACK = "M8 4.400a3.600 3.600 0 1 0 0 7.200 3.600 3.600 0 0 0 0-7.200z";
/** What the marks are drawn in: the stylesheet's `--mark-*` colours and its typeface, read by `restyle`. */
const look = {
  ink: "#0f1114",
  paper: "#f4f5f7",
  subject: "#6aa5ff",
  player: "#f4c542",
  monster: "#ff6b6b",
  animal: "#f4f5f7",
  thing: "#a3a7ae",
  chest: "#c9a36a",
  face: "ui-sans-serif, system-ui, sans-serif",
};
/** Take the marks' colours and the lettering face from the page's styles: call it when the theme changes. */
export function restyle(): void {
  const css = getComputedStyle(document.documentElement);
  for (const name of ["ink", "paper", "subject", "player", "monster", "animal", "thing", "chest"] as const) {
    look[name] = css.getPropertyValue(`--mark-${name}`).trim() || look[name];
  }
  look.face = css.getPropertyValue("--font-sans").trim() || look.face;
}
/** Heads, as pictures from the address the server names (`[map] heads`): a player's from their
 * uuid, a creature's from the skin that looks like it. One that hasn't arrived, or never will,
 * leaves the plain mark in its place. */
let headsFrom: string | null = null;
let onHead = (): void => {};
const heads = new Map<string, HTMLImageElement | null>();
/** Where heads come from, and what to call when one arrives (the map draws again). */
export function useHeads(template: string | null, arrived: () => void): void {
  headsFrom = template;
  onHead = arrived;
}
/** The address of the head for a player's uuid or a skin's texture id, if heads are on. */
export const headUrl = (id: string | null | undefined): string | null => (headsFrom && id ? headsFrom.replace("{uuid}", encodeURIComponent(id)) : null);
function head(id: string | null | undefined): HTMLImageElement | null {
  const url = headUrl(id);
  if (!url || !id) return null;
  const known = heads.get(id);
  if (known !== undefined) return known?.complete && known.naturalWidth ? known : null;
  const img = new Image();
  img.onload = () => onHead();
  img.onerror = () => heads.set(id, null);
  img.src = url;
  heads.set(id, img);
  return null;
}
/** A head as a small square picture with a dark edge, and a ring around it when it is chosen or
 * is one of the players being watched. Without the edge it is a ghost of a head: something under the ground. */
function drawHead(ctx: CanvasRenderingContext2D, img: HTMLImageElement, px: number, py: number, side: number, ring: string | null = null, edge = true): void {
  const [x, y] = [Math.round(px - side / 2), Math.round(py - side / 2)];
  ctx.save();
  ctx.imageSmoothingEnabled = false;
  if (edge) {
    ctx.lineJoin = "round";
    ctx.lineWidth = 3;
    ctx.strokeStyle = look.ink;
    ctx.strokeRect(x, y, side, side);
  }
  ctx.drawImage(img, x, y, side, side);
  if (ring) {
    ctx.lineWidth = 2;
    ctx.strokeStyle = ring;
    ctx.beginPath();
    ctx.roundRect(x - 3.5, y - 3.5, side + 7, side + 7, 4);
    ctx.stroke();
  }
  ctx.restore();
}
/** A name beside a mark, set like a place name: light letters with a dark edge, legible on any terrain. */
function letter(ctx: CanvasRenderingContext2D, text: string, x: number, y: number, colour = look.paper): void {
  ctx.font = `500 13px ${look.face}`;
  ctx.textBaseline = "middle";
  ctx.lineJoin = "round";
  ctx.lineWidth = 3.5;
  ctx.strokeStyle = faint(look.ink, 0.9);
  ctx.strokeText(text, x, y);
  ctx.fillStyle = colour;
  ctx.fillText(text, x, y);
}
type Box = [x0: number, y0: number, x1: number, y1: number];
const overlap = (a: Box, b: Box): boolean => a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3];
/** How many are gathered in one mark: a small dark pill at its corner. */
function tally(ctx: CanvasRenderingContext2D, n: number, x: number, y: number): void {
  const text = n > 99 ? "99+" : String(n);
  ctx.font = `500 11px ${look.face}`;
  ctx.textBaseline = "middle";
  const w = Math.max(15, ctx.measureText(text).width + 8);
  ctx.beginPath();
  ctx.roundRect(x - w / 2, y - 7.5, w, 15, 7.5);
  ctx.fillStyle = look.ink;
  ctx.fill();
  ctx.lineWidth = 1;
  ctx.strokeStyle = faint(look.paper, 0.35);
  ctx.stroke();
  ctx.fillStyle = look.paper;
  ctx.textAlign = "center";
  ctx.fillText(text, x, y + 0.5);
  ctx.textAlign = "start";
}
/** A colour of the look, see-through. */
const faint = (colour: string, alpha: number): string => `color-mix(in srgb, ${colour} ${Math.round(alpha * 100)}%, transparent)`;
/** Which of the marks' colours a structure's glyph takes: player-made, a place people live, a place that bites. */
const SEALS: Record<string, "subject" | "player" | "monster"> = {
  village: "player",
  library: "player",
  base: "subject",
  portal: "subject",
  ruined_portal: "subject",
  fortress: "monster",
  bastion: "monster",
};
/** Places there are hundreds of, all underground: drawn smaller, and not at all from far away. */
const MINOR = new Set(["dungeon", "geode", "mineshaft"]);
const MINOR_FROM = 1;
const paths = new Map<string, Path2D>();
const glyph = (kind: string): Path2D => {
  let p = paths.get(kind);
  if (!p) paths.set(kind, (p = new Path2D(GLYPHS[kind] ?? FALLBACK)));
  return p;
};
export const sealColour = (kind: string): string => look[SEALS[kind] ?? "paper"];
export const glyphPath = (kind: string): string => GLYPHS[kind] ?? FALLBACK;
export const label = (kind: string): string => kind.replace(/_/g, " ");

export interface Scene {
  camera: Camera;
  size: Size;
  dpr: number;
  structures: Structure[];
  hiddenKinds: Set<string>;
  markers: Marker[];
  subjects: Subject[];
  entities: Entity[];
  /** How many blocks under the surface an entity is: 0 on it or above it. */
  below: (e: Entity) => number;
  /** Where a project's work is, and how much of each box is done. */
  areas: Area[];
  /** The subjects' routes, targets, work areas and trails, already placed on the screen. */
  strokes: Stroke[];
  /** A project's design from above, a pixel a column from (x0, z0), or nothing to draw. */
  design: { image: CanvasImageSource & { width: number; height: number }; x0: number; z0: number } | null;
  /** Containers a subject has looked into, and how many of what is being searched for each holds. */
  containers: Stored[];
  holding: Map<Stored, number> | null;
  /** Unix seconds, for how long ago someone was last seen. */
  now: number;
  grid: Grid | null;
  chunkGrid: boolean;
  hover: [number, number] | null;
  selected: Hit | null;
  pin: { x: number; z: number; label: string } | null;
}
export type Hit =
  | { type: "structure"; item: Structure }
  | { type: "marker"; item: Marker }
  | { type: "cell"; item: Cell }
  | { type: "subject"; item: Subject }
  /** `n` of the same kind are gathered in the mark that was picked. */
  | { type: "entity"; item: Entity; n?: number }
  | { type: "container"; item: Stored };

/** How each class of entity is drawn, bottom to top: the colour and size of its plain mark, the
 * scale (pixels per block) it appears from, so a zoomed-out map stays a map, and how big its face
 * is. A face is eight pixels across, so it is drawn at a whole multiple of eight and stays crisp. */
const MARKS: Record<EntityClass, { colour: "thing" | "animal" | "monster" | "player"; r: number; from: number; order: number; face: number }> = {
  item: { colour: "thing", r: 2, from: 4, order: 0, face: 0 },
  vehicle: { colour: "thing", r: 3, from: 2, order: 1, face: 0 },
  creature: { colour: "animal", r: 3.5, from: 1.5, order: 2, face: 16 },
  monster: { colour: "monster", r: 4, from: 1.5, order: 3, face: 16 },
  player: { colour: "player", r: 6, from: 0, order: 4, face: 24 },
};
/** Creatures of a kind closer together than this (in pixels) are drawn as one, with how many. */
const GATHER = 30;
/** What is under the surface appears from this scale. */
const UNDER_FROM = 3;

/** Containers appear from this many pixels per block: up close they are furniture, from afar they are noise. */
const CHESTS_FROM = 4;

export class Overlay {
  private ctx: CanvasRenderingContext2D;
  private hits: { x: number; y: number; r: number; hit: Hit }[] = [];
  /** Where the players' heads and the names already set are, so the next name keeps clear of them. */
  private taken: Box[] = [];
  constructor(readonly canvas: HTMLCanvasElement) {
    this.ctx = canvas.getContext("2d")!;
  }

  /** What's under a screen point, topmost first. */
  pick(px: number, py: number): Hit | null {
    for (let i = this.hits.length - 1; i >= 0; i--) {
      const h = this.hits[i]!;
      if (Math.hypot(px - h.x, py - h.y) <= h.r) return h.hit;
    }
    return null;
  }

  draw(s: Scene): void {
    const { ctx } = this;
    const [w, h] = [Math.round(s.size.w * s.dpr), Math.round(s.size.h * s.dpr)];
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    ctx.setTransform(s.dpr, 0, 0, s.dpr, 0, 0);
    ctx.clearRect(0, 0, s.size.w, s.size.h);
    this.hits = [];
    // the heads of the players being watched are spoken for before any name is set
    this.taken = s.subjects.map((p) => {
      const [px, py] = toScreen(s.camera, s.size, p.x, p.z);
      return [px - 16, py - 16, px + 16, py + 16];
    });
    if (s.design) {
      const [px, py] = toScreen(s.camera, s.size, s.design.x0, s.design.z0);
      ctx.imageSmoothingEnabled = false;
      ctx.drawImage(s.design.image, px, py, s.design.image.width * s.camera.scale, s.design.image.height * s.camera.scale);
    } else this.areas(s); // how much is left is shaded over the land as it is, not over the design
    this.strokes(s.strokes);
    if (s.chunkGrid) this.chunkGrid(s);
    if (s.grid) this.cells(s, s.grid);
    if (s.hover && s.camera.scale >= 6) this.block(s, s.hover);
    this.structures(s);
    this.markers(s);
    if (s.pin) this.pin(s, s.pin.x, s.pin.z, look.monster, s.pin.label, false);
    this.containers(s);
    this.entities(s);
    for (const subject of s.subjects) this.subject(s, subject);
  }

  /** Lines over the land: a dark edge under each so it reads on grass and on stone alike. */
  strokes(list: Stroke[]): void {
    const { ctx } = this;
    ctx.save();
    ctx.lineJoin = "round";
    ctx.lineCap = "round";
    for (const s of list) {
      const colour = look[s.colour];
      ctx.beginPath();
      s.points.forEach(([x, y], i) => (i ? ctx.lineTo(x, y) : ctx.moveTo(x, y)));
      ctx.setLineDash(s.dash ?? []);
      if (s.fill) {
        ctx.closePath();
        ctx.globalAlpha = s.fill;
        ctx.fillStyle = colour;
        ctx.fill();
      }
      if (s.points.length > 1) {
        ctx.globalAlpha = s.alpha * 0.55;
        ctx.lineWidth = s.width + 2.5;
        ctx.strokeStyle = look.ink;
        ctx.stroke();
        ctx.globalAlpha = s.alpha;
        ctx.lineWidth = s.width;
        ctx.strokeStyle = colour;
        ctx.stroke();
      }
      if (s.ring) {
        const [x, y] = s.points[s.points.length - 1]!;
        ctx.setLineDash([]);
        ctx.globalAlpha = 1;
        for (const [r, w, c] of [[7, 4.5, look.ink], [7, 2, colour]] as const) {
          ctx.beginPath();
          ctx.arc(x, y, r, 0, Math.PI * 2);
          ctx.lineWidth = w;
          ctx.strokeStyle = c;
          ctx.stroke();
        }
        ctx.beginPath();
        ctx.arc(x, y, 2, 0, Math.PI * 2);
        ctx.fillStyle = colour;
        ctx.fill();
      }
    }
    ctx.restore();
  }

  /** Over the land in three dimensions: who is where, already placed on the screen. Nothing else of the flat map's signs is drawn. */
  marks(size: Size, dpr: number, strokes: Stroke[], list: { px: number; py: number; name: string | null; uuid?: string | null; subject: boolean; live: boolean; creature?: "monster" | "animal" }[]): void {
    const { ctx } = this;
    const [w, h] = [Math.round(size.w * dpr), Math.round(size.h * dpr)];
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, size.w, size.h);
    this.hits = [];
    this.strokes(strokes);
    this.taken = list.filter((m) => !m.creature).map((m) => [m.px - 14, m.py - 14, m.px + 14, m.py + 14]);
    // creatures first, as small dots under everyone's heads
    for (const m of list) {
      if (!m.creature) continue;
      ctx.beginPath();
      ctx.arc(m.px, m.py, 3.5, 0, Math.PI * 2);
      ctx.fillStyle = look[m.creature];
      ctx.fill();
      ctx.lineWidth = 1.5;
      ctx.strokeStyle = look.ink;
      ctx.stroke();
    }
    for (const m of list) {
      if (m.creature) continue;
      const colour = m.subject ? (m.live ? look.subject : look.thing) : look.player;
      const face = head(m.uuid);
      const side = m.subject ? 24 : 18;
      // a pin down to where they stand
      ctx.beginPath();
      ctx.moveTo(m.px, m.py + side / 2);
      ctx.lineTo(m.px, m.py + side / 2 + 10);
      ctx.lineWidth = 3;
      ctx.strokeStyle = look.ink;
      ctx.stroke();
      ctx.lineWidth = 1.5;
      ctx.strokeStyle = colour;
      ctx.stroke();
      if (face) drawHead(ctx, face, m.px, m.py, side, colour);
      else {
        ctx.beginPath();
        ctx.arc(m.px, m.py, side / 2.6, 0, Math.PI * 2);
        ctx.fillStyle = colour;
        ctx.fill();
        ctx.lineWidth = 2;
        ctx.strokeStyle = look.ink;
        ctx.stroke();
      }
      if (m.name) this.name(m.name, m.px, m.py, side / 2 + 2, m.live ? look.paper : look.thing);
    }
  }

  /** A project's boxes: what is still to do is shaded, the more the darker; what is done keeps a thin line. */
  private areas(s: Scene): void {
    const { ctx } = this;
    for (const a of s.areas) {
      const [x0, z0, x1, z1] = a.box;
      const [px, py] = toScreen(s.camera, s.size, Math.min(x0, x1), Math.min(z0, z1));
      const [w, h] = [(Math.abs(x1 - x0) + 1) * s.camera.scale, (Math.abs(z1 - z0) + 1) * s.camera.scale];
      if (px > s.size.w || py > s.size.h || px + w < 0 || py + h < 0) continue;
      const left = 1 - Math.min(1, Math.max(0, a.done ?? 0));
      // plain colours and the canvas's own alpha: a colour worked out per box is parsed per box
      if (left > 0.002) {
        ctx.globalAlpha = 0.1 + 0.3 * left;
        ctx.fillStyle = look.player;
        ctx.fillRect(px, py, w, h);
      }
      if (w >= 6) {
        ctx.globalAlpha = left > 0.002 ? 0.7 : 0.35;
        ctx.lineWidth = 1;
        ctx.strokeStyle = left > 0.002 ? look.player : look.paper;
        ctx.strokeRect(Math.round(px) + 0.5, Math.round(py) + 0.5, Math.round(w) - 1, Math.round(h) - 1);
      }
      ctx.globalAlpha = 1;
      if (a.label && w > 70 && h > 22) {
        ctx.font = `600 12px ${look.face}`;
        ctx.textBaseline = "top";
        ctx.lineWidth = 3;
        ctx.lineJoin = "round";
        ctx.strokeStyle = faint(look.ink, 0.9);
        ctx.strokeText(a.label, px + 5, py + 5);
        ctx.fillStyle = look.paper;
        ctx.fillText(a.label, px + 5, py + 5);
      }
    }
  }

  private chunkGrid(s: Scene): void {
    const { ctx } = this;
    const [x0, z0, x1, z1] = bounds(s.camera, s.size);
    const step = s.camera.scale >= 1.5 ? 16 : s.camera.scale >= 0.06 ? 512 : 8192;
    ctx.beginPath();
    for (let x = Math.ceil(x0 / step) * step; x <= x1; x += step) {
      const [px] = toScreen(s.camera, s.size, x, 0);
      ctx.moveTo(Math.round(px) + 0.5, 0);
      ctx.lineTo(Math.round(px) + 0.5, s.size.h);
    }
    for (let z = Math.ceil(z0 / step) * step; z <= z1; z += step) {
      const [, py] = toScreen(s.camera, s.size, 0, z);
      ctx.moveTo(0, Math.round(py) + 0.5);
      ctx.lineTo(s.size.w, Math.round(py) + 0.5);
    }
    ctx.strokeStyle = faint(look.ink, 0.38);
    ctx.lineWidth = 1;
    ctx.stroke();
  }

  /** The placement grid of a structure set: where a candidate can be, and how much of that we've seen. */
  private cells(s: Scene, grid: Grid): void {
    const { ctx } = this;
    const side = (grid.spacing - grid.separation) * 16;
    for (const c of grid.cells) {
      const [px, py] = toScreen(s.camera, s.size, c.cx * grid.spacing * 16, c.cz * grid.spacing * 16);
      const [cell, area] = [grid.spacing * 16 * s.camera.scale, side * s.camera.scale];
      if (px > s.size.w || py > s.size.h || px + cell < 0 || py + cell < 0) continue;
      const share = c.total ? c.known / c.total : 0;
      const done = c.found || share >= 0.999 || c.candidate_known === true;
      ctx.lineWidth = 1;
      ctx.strokeStyle = faint(look.ink, 0.6);
      ctx.setLineDash([6, 5]);
      ctx.strokeRect(Math.round(px) + 0.5, Math.round(py) + 0.5, cell, cell);
      ctx.setLineDash([]);
      // the part of the cell a structure can start in
      ctx.fillStyle = c.found ? faint(look.subject, 0.18) : done ? faint(look.ink, 0.14) : faint(look.monster, 0.12);
      ctx.fillRect(px, py, area, area);
      ctx.strokeStyle = c.found ? faint(look.subject, 0.95) : done ? faint(look.ink, 0.55) : faint(look.monster, 0.9);
      ctx.strokeRect(Math.round(px) + 0.5, Math.round(py) + 0.5, area, area);
      if (c.candidate) {
        const [qx, qy] = toScreen(s.camera, s.size, c.candidate[0] * 16 + 8, c.candidate[1] * 16 + 8);
        ctx.beginPath();
        ctx.moveTo(qx - 6, qy);
        ctx.lineTo(qx + 6, qy);
        ctx.moveTo(qx, qy - 6);
        ctx.lineTo(qx, qy + 6);
        ctx.lineWidth = 2;
        ctx.strokeStyle = c.candidate_known ? faint(look.ink, 0.75) : look.monster;
        ctx.stroke();
        this.hits.push({ x: qx, y: qy, r: 10, hit: { type: "cell", item: c } });
      }
      if (area > 64) {
        ctx.font = `500 13px ${look.face}`;
        ctx.textBaseline = "top";
        const text = c.found ? "found" : c.candidate_known === true ? "spot seen" : c.candidate_known === false ? "not seen yet" : `${Math.round(share * 100)}% seen`;
        ctx.lineWidth = 3;
        ctx.lineJoin = "round";
        ctx.strokeStyle = faint(look.ink, 0.9);
        ctx.strokeText(text, px + 6, py + 5);
        ctx.fillStyle = look.paper;
        ctx.fillText(text, px + 6, py + 5);
      }
      if (!c.candidate) this.hits.push({ x: px + area / 2, y: py + area / 2, r: Math.max(8, area / 2), hit: { type: "cell", item: c } });
    }
  }

  private block(s: Scene, [x, z]: [number, number]): void {
    const [px, py] = toScreen(s.camera, s.size, Math.floor(x), Math.floor(z));
    this.ctx.strokeStyle = "rgba(255, 255, 255, 0.85)";
    this.ctx.lineWidth = 1;
    this.ctx.strokeRect(px + 0.5, py + 0.5, s.camera.scale - 1, s.camera.scale - 1);
  }

  private structures(s: Scene): void {
    const { ctx } = this;
    // one seal per 26px cell of the screen, so a zoomed-out map stays readable
    const taken = new Set<number>();
    for (const item of s.structures) {
      if (s.hiddenKinds.has(item.kind)) continue;
      const chosen = s.selected?.type === "structure" && s.selected.item === item;
      const minor = MINOR.has(item.kind);
      if (minor && !chosen && s.camera.scale < MINOR_FROM) continue;
      const [px, py] = toScreen(s.camera, s.size, item.x + 0.5, item.z + 0.5);
      if (px < -16 || py < -16 || px > s.size.w + 16 || py > s.size.h + 16) continue;
      const cell = Math.floor(px / 26) * 4096 + Math.floor(py / 26);
      if (taken.has(cell)) continue;
      taken.add(cell);
      this.seal(px, py, item.kind, chosen, minor && !chosen ? 0.72 : 1);
      this.hits.push({ x: px, y: py, r: minor ? 9 : 12, hit: { type: "structure", item } });
    }
  }
  private seal(px: number, py: number, kind: string, chosen: boolean, size = 1): void {
    const { ctx } = this;
    ctx.save();
    ctx.translate(px, py);
    ctx.scale(size, size);
    ctx.beginPath();
    ctx.arc(0, 0, chosen ? 12 : 10, 0, Math.PI * 2);
    ctx.fillStyle = look.ink;
    ctx.fill();
    ctx.lineWidth = chosen ? 2.5 : 1.5;
    ctx.strokeStyle = chosen ? look.paper : faint(look.paper, size < 1 ? 0.3 : 0.45);
    ctx.stroke();
    ctx.translate(-8, -8);
    ctx.strokeStyle = sealColour(kind);
    ctx.lineWidth = 1.3;
    ctx.lineJoin = "round";
    ctx.lineCap = "round";
    ctx.stroke(glyph(kind));
    ctx.restore();
  }

  private markers(s: Scene): void {
    for (const m of s.markers) {
      const [px, py] = toScreen(s.camera, s.size, m.x + 0.5, m.z + 0.5);
      if (px < -80 || py < -30 || px > s.size.w + 80 || py > s.size.h + 40) continue;
      const chosen = s.selected?.type === "marker" && s.selected.item.id === m.id;
      this.pin(s, m.x, m.z, m.color || look.monster, m.label, chosen);
      this.hits.push({ x: px + 6, y: py - 16, r: 16, hit: { type: "marker", item: m } });
    }
  }
  /** A map pin: a banner on a short pole, with its name set like a place name. */
  private pin(s: Scene, x: number, z: number, colour: string, text: string, chosen: boolean): void {
    const { ctx } = this;
    const [px, py] = toScreen(s.camera, s.size, x + 0.5, z + 0.5);
    ctx.lineWidth = 2;
    ctx.strokeStyle = look.ink;
    ctx.beginPath();
    ctx.moveTo(px, py);
    ctx.lineTo(px, py - 28);
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(px + 1, py - 28);
    ctx.lineTo(px + 20, py - 28);
    ctx.lineTo(px + 15, py - 21);
    ctx.lineTo(px + 20, py - 14);
    ctx.lineTo(px + 1, py - 14);
    ctx.closePath();
    ctx.fillStyle = colour;
    ctx.fill();
    ctx.lineWidth = chosen ? 2.5 : 1.25;
    ctx.strokeStyle = chosen ? look.paper : look.ink;
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(px, py, 2.2, 0, Math.PI * 2);
    ctx.fillStyle = look.ink;
    ctx.fill();
    if (text) {
      ctx.font = `500 13px ${look.face}`;
      ctx.textBaseline = "middle";
      ctx.lineWidth = 3.5;
      ctx.lineJoin = "round";
      ctx.strokeStyle = faint(look.ink, 0.9);
      ctx.strokeText(text, px + 26, py - 20);
      ctx.fillStyle = look.paper;
      ctx.fillText(text, px + 26, py - 20);
    }
  }

  /** A small chest where a subject has looked into a container. One that holds what is being searched for stands out at any zoom, with how many. */
  private containers(s: Scene): void {
    const { ctx } = this;
    for (const c of s.containers) {
      const count = s.holding?.get(c);
      if (count === undefined && (s.holding || s.camera.scale < CHESTS_FROM)) continue;
      const [px, py] = toScreen(s.camera, s.size, c.x + 0.5, c.z + 0.5);
      if (px < -20 || py < -20 || px > s.size.w + 20 || py > s.size.h + 20) continue;
      const chosen = s.selected?.type === "container" && s.selected.item === c;
      const [w, h] = count === undefined ? [10, 8] : [13, 10.5];
      ctx.beginPath();
      ctx.roundRect(px - w / 2, py - h / 2, w, h, 1.5);
      ctx.fillStyle = count === undefined ? look.chest : look.player;
      ctx.fill();
      ctx.lineWidth = 1.25;
      ctx.lineJoin = "round";
      ctx.strokeStyle = look.ink;
      ctx.stroke();
      // the lid's edge and the latch
      ctx.beginPath();
      ctx.moveTo(px - w / 2, py - h / 6);
      ctx.lineTo(px + w / 2, py - h / 6);
      ctx.moveTo(px, py - h / 6);
      ctx.lineTo(px, py + h / 8);
      ctx.stroke();
      if (chosen) {
        ctx.beginPath();
        ctx.roundRect(px - w / 2 - 3.5, py - h / 2 - 3.5, w + 7, h + 7, 3);
        ctx.lineWidth = 2;
        ctx.strokeStyle = look.paper;
        ctx.stroke();
      }
      if (count !== undefined) {
        const text = count.toLocaleString("en-US");
        ctx.font = `500 13px ${look.face}`;
        ctx.textBaseline = "middle";
        ctx.lineWidth = 3.5;
        ctx.strokeStyle = faint(look.ink, 0.9);
        ctx.strokeText(text, px + 11, py);
        ctx.fillStyle = look.paper;
        ctx.fillText(text, px + 11, py);
      }
      this.hits.push({ x: px, y: py, r: 9, hit: { type: "container", item: c } });
    }
  }

  /** A name beside a mark `reach` pixels wide: to its right if nothing is there, else to its left,
   * under it or over it. Whichever it gets, the next name keeps clear of. */
  private name(text: string, px: number, py: number, reach: number, colour = look.paper): void {
    const { ctx } = this;
    ctx.font = `500 13px ${look.face}`;
    const w = ctx.measureText(text).width;
    const gap = reach + 7;
    const spots: [number, number][] = [
      [px + gap, py],
      [px - gap - w, py],
      [px - w / 2, py + gap + 7],
      [px - w / 2, py - gap - 7],
    ];
    const box = ([x, y]: [number, number]): Box => [x - 2, y - 9, x + w + 2, y + 9];
    const [x, y] = spots.find((at) => !this.taken.some((t) => overlap(t, box(at)))) ?? spots[0]!;
    this.taken.push(box([x, y]));
    letter(ctx, text, x, y, colour);
  }

  /** A player being watched: their head in a ring of the key colour, a point on the ring showing
   * which way they look, and their name. Without a head, the arrow they always had. */
  private subject(s: Scene, p: Subject): void {
    const { ctx } = this;
    const [px, py] = toScreen(s.camera, s.size, p.x, p.z);
    const colour = p.live ? look.subject : look.thing;
    const chosen = s.selected?.type === "subject" && s.selected.item.name === p.name;
    const face = head(p.uuid);
    // Minecraft yaw: 0 faces south (+z), turning clockwise seen from above
    const turn = ((p.yaw + 180) * Math.PI) / 180;
    ctx.save();
    ctx.translate(px, py);
    ctx.rotate(turn);
    ctx.beginPath();
    if (face) {
      ctx.moveTo(0, -24);
      ctx.lineTo(6, -15.5);
      ctx.lineTo(-6, -15.5);
    } else {
      ctx.moveTo(0, -11);
      ctx.lineTo(7.5, 8);
      ctx.lineTo(0, 4);
      ctx.lineTo(-7.5, 8);
    }
    ctx.closePath();
    ctx.lineJoin = "round";
    ctx.lineWidth = 3;
    ctx.strokeStyle = look.ink;
    ctx.stroke();
    ctx.fillStyle = colour;
    ctx.fill();
    ctx.restore();
    if (face) {
      ctx.save();
      if (!p.live) ctx.globalAlpha = 0.62;
      drawHead(ctx, face, px, py, 24, chosen ? look.paper : colour);
      ctx.restore();
    }
    this.name(p.name, px, py, face ? 16 : 8, p.live ? look.paper : look.thing);
    this.hits.push({ x: px, y: py, r: face ? 17 : 13, hit: { type: "subject", item: p } });
  }

  /** Players with their head and their name. Creatures with the face of their kind, and where
   * several of a kind stand together, one face and how many. Things as small marks. Whatever is in
   * a cave under the surface is drawn faint and small: it is there, but not up here. */
  private entities(s: Scene): void {
    const { ctx } = this;
    const points = [];
    for (const e of s.entities) {
      if (s.camera.scale < MARKS[e.class].from) continue;
      const [x, y] = toScreen(s.camera, s.size, e.x, e.z);
      if (x < -160 || y < -24 || x > s.size.w + 24 || y > s.size.h + 24) continue;
      const under = e.class !== "player" && s.below(e) > 0;
      // what is down in the caves only shows from close up: from afar it is noise under the land
      if (under && s.camera.scale < UNDER_FROM) continue;
      // a player is always themselves; the rest gather by kind, above and below ground apart
      const group = e.class === "player" ? `player ${e.id}` : `${e.kind} ${under ? "under" : "over"}`;
      points.push({ x, y, group, item: { e, under } });
    }
    const spots = gather(points, GATHER).sort((a, b) => MARKS[a.items[0]!.e.class].order - MARKS[b.items[0]!.e.class].order || Number(b.items[0]!.under) - Number(a.items[0]!.under));
    for (const spot of spots) {
      const { e, under } = spot.items[0]!;
      const n = spot.items.length;
      const [px, py] = [spot.x, spot.y];
      const mark = MARKS[e.class];
      const chosen = s.selected?.type === "entity" && spot.items.some((i) => i.e === s.selected!.item);
      const away = e.left !== null;
      const face = e.class === "player" ? head(e.uuid) : mark.face ? head(mobSkin(e.kind)) : null;
      const side = mark.face;
      ctx.save();
      if (under) ctx.globalAlpha = 0.45;
      else if (away) ctx.globalAlpha = 0.62;
      if (face) drawHead(ctx, face, px, py, side, chosen ? look.paper : null, !under);
      else {
        const r = under ? mark.r - 0.5 : mark.r;
        ctx.beginPath();
        if (e.class === "vehicle" || e.class === "item") ctx.rect(px - r, py - r, r * 2, r * 2);
        else ctx.arc(px, py, r, 0, Math.PI * 2);
        ctx.lineJoin = "round";
        if (!under) {
          ctx.lineWidth = 3;
          ctx.strokeStyle = look.ink;
          ctx.stroke();
        }
        ctx.fillStyle = look[mark.colour];
        ctx.fill();
        if (chosen) {
          ctx.beginPath();
          ctx.arc(px, py, r + 4, 0, Math.PI * 2);
          ctx.lineWidth = 2;
          ctx.strokeStyle = look.paper;
          ctx.stroke();
        }
      }
      const reach = face ? side / 2 : mark.r;
      // how many, for what has a face or stands for a creature; a heap of dropped items is just a heap
      if (n > 1 && mark.face) tally(ctx, n, px + reach + 3, py + reach + 1);
      if (e.class === "player") {
        this.taken.push([px - reach, py - reach, px + reach, py + reach]);
        this.name(away ? `${e.name ?? "player"}, seen ${age(s.now - e.left!)}` : (e.name ?? "player"), px, py, reach);
      }
      ctx.restore();
      this.hits.push({ x: px, y: py, r: Math.max(9, reach + 3), hit: { type: "entity", item: e, ...(n > 1 ? { n } : {}) } });
    }
  }
}
