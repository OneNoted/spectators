// Everything drawn on top of the terrain: grids, structures, markers, and who and what is there now.

import type { Cell, Grid, Marker, Stored, Structure, Subject } from "./api";
import { age, bounds, toScreen, type Camera, type Size } from "./camera";
import type { Entity, EntityClass } from "./entities";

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
/** Players' heads, as pictures from the address the server names (`[map] heads`). A head that
 * hasn't arrived, or never will, leaves the plain mark in its place. */
let headsFrom: string | null = null;
let onHead = (): void => {};
const heads = new Map<string, HTMLImageElement | null>();
/** Where heads come from, and what to call when one arrives (the map draws again). */
export function useHeads(template: string | null, arrived: () => void): void {
  headsFrom = template;
  onHead = arrived;
}
/** The address of a player's head, if heads are on. */
export const headUrl = (uuid: string | null | undefined): string | null => (headsFrom && uuid ? headsFrom.replace("{uuid}", encodeURIComponent(uuid)) : null);
function head(uuid: string | null | undefined): HTMLImageElement | null {
  const url = headUrl(uuid);
  if (!url || !uuid) return null;
  const known = heads.get(uuid);
  if (known !== undefined) return known?.complete && known.naturalWidth ? known : null;
  const img = new Image();
  img.onload = () => onHead();
  img.onerror = () => heads.set(uuid, null);
  img.src = url;
  heads.set(uuid, img);
  return null;
}
/** A head as a small square picture with a dark edge, and a ring when chosen. */
function drawHead(ctx: CanvasRenderingContext2D, img: HTMLImageElement, px: number, py: number, side: number, ring: string | null): void {
  const [x, y] = [Math.round(px - side / 2), Math.round(py - side / 2)];
  ctx.save();
  ctx.imageSmoothingEnabled = false;
  ctx.drawImage(img, x, y, side, side);
  ctx.lineJoin = "round";
  ctx.lineWidth = 1.5;
  ctx.strokeStyle = look.ink;
  ctx.strokeRect(x - 0.75, y - 0.75, side + 1.5, side + 1.5);
  if (ring) {
    ctx.lineWidth = 2;
    ctx.strokeStyle = ring;
    ctx.strokeRect(x - 3, y - 3, side + 6, side + 6);
  }
  ctx.restore();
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
  | { type: "entity"; item: Entity }
  | { type: "container"; item: Stored };

/** How each class of entity is drawn, bottom to top, and the scale (pixels per block) it appears from: a zoomed-out map stays a map. */
const MARKS: Record<EntityClass, { colour: "thing" | "animal" | "monster" | "player"; r: number; from: number; order: number }> = {
  item: { colour: "thing", r: 2.5, from: 3, order: 0 },
  vehicle: { colour: "thing", r: 3.5, from: 1.5, order: 1 },
  creature: { colour: "animal", r: 3.5, from: 1.5, order: 2 },
  monster: { colour: "monster", r: 4.5, from: 1.5, order: 3 },
  player: { colour: "player", r: 6, from: 0, order: 4 },
};

/** Containers appear from this many pixels per block: up close they are furniture, from afar they are noise. */
const CHESTS_FROM = 2;

export class Overlay {
  private ctx: CanvasRenderingContext2D;
  private hits: { x: number; y: number; r: number; hit: Hit }[] = [];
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
        ctx.font = `600 12px ${look.face}`;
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
      const [px, py] = toScreen(s.camera, s.size, item.x + 0.5, item.z + 0.5);
      if (px < -16 || py < -16 || px > s.size.w + 16 || py > s.size.h + 16) continue;
      const cell = Math.floor(px / 26) * 4096 + Math.floor(py / 26);
      if (taken.has(cell)) continue;
      taken.add(cell);
      const chosen = s.selected?.type === "structure" && s.selected.item === item;
      this.seal(px, py, item.kind, chosen);
      this.hits.push({ x: px, y: py, r: 12, hit: { type: "structure", item } });
    }
  }
  private seal(px: number, py: number, kind: string, chosen: boolean): void {
    const { ctx } = this;
    const r = chosen ? 12 : 10;
    ctx.beginPath();
    ctx.arc(px, py, r, 0, Math.PI * 2);
    ctx.fillStyle = look.ink;
    ctx.fill();
    ctx.lineWidth = chosen ? 2.5 : 1.5;
    ctx.strokeStyle = chosen ? look.paper : faint(look.paper, 0.35);
    ctx.stroke();
    ctx.save();
    ctx.translate(px - 8, py - 8);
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
      ctx.font = `600 13px ${look.face}`;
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
        ctx.font = `600 13px ${look.face}`;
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

  private subject(s: Scene, p: Subject): void {
    const { ctx } = this;
    const [px, py] = toScreen(s.camera, s.size, p.x, p.z);
    ctx.save();
    ctx.translate(px, py);
    // Minecraft yaw: 0 faces south (+z), turning clockwise seen from above
    ctx.rotate(((p.yaw + 180) * Math.PI) / 180);
    ctx.beginPath();
    ctx.moveTo(0, -11);
    ctx.lineTo(7.5, 8);
    ctx.lineTo(0, 4);
    ctx.lineTo(-7.5, 8);
    ctx.closePath();
    ctx.fillStyle = p.live ? look.subject : look.thing;
    ctx.fill();
    ctx.lineWidth = 2;
    ctx.lineJoin = "round";
    ctx.strokeStyle = look.ink;
    ctx.stroke();
    ctx.restore();
    ctx.font = `600 13px ${look.face}`;
    ctx.textBaseline = "middle";
    ctx.lineWidth = 3.5;
    ctx.lineJoin = "round";
    ctx.strokeStyle = faint(look.ink, 0.9);
    const face = head(p.uuid);
    if (face) drawHead(ctx, face, px + 22, py, 16, null);
    const at = face ? px + 35 : px + 14;
    ctx.strokeText(p.name, at, py);
    ctx.fillStyle = p.live ? look.paper : look.thing;
    ctx.fillText(p.name, at, py);
    this.hits.push({ x: px, y: py, r: 13, hit: { type: "subject", item: p } });
  }

  /** Players as a ringed dot with their name; creatures and things as small marks, a shape per
   * class. Whatever is in a cave under the surface is drawn hollow: it is there, but not up here. */
  private entities(s: Scene): void {
    const { ctx } = this;
    const shown = s.entities.filter((e) => s.camera.scale >= MARKS[e.class].from).sort((a, b) => MARKS[a.class].order - MARKS[b.class].order);
    for (const e of shown) {
      const [px, py] = toScreen(s.camera, s.size, e.x, e.z);
      if (px < -160 || py < -20 || px > s.size.w + 20 || py > s.size.h + 20) continue;
      const { r } = MARKS[e.class];
      const colour = look[MARKS[e.class].colour];
      const chosen = s.selected?.type === "entity" && s.selected.item === e;
      const away = e.left !== null;
      const hollow = e.class !== "player" && s.below(e) > 0;
      const face = e.class === "player" ? head(e.uuid) : null;
      if (face) {
        ctx.save();
        if (away) ctx.globalAlpha = 0.62;
        drawHead(ctx, face, px, py, 16, chosen ? look.paper : null);
        const text = away ? `${e.name ?? "player"}, seen ${age(s.now - e.left!)}` : (e.name ?? "player");
        ctx.font = `600 13px ${look.face}`;
        ctx.textBaseline = "middle";
        ctx.lineWidth = 3.5;
        ctx.lineJoin = "round";
        ctx.strokeStyle = faint(look.ink, 0.9);
        ctx.strokeText(text, px + 14, py);
        ctx.fillStyle = look.paper;
        ctx.fillText(text, px + 14, py);
        ctx.restore();
        this.hits.push({ x: px, y: py, r: 12, hit: { type: "entity", item: e } });
        continue;
      }
      ctx.save();
      if (away) ctx.globalAlpha = 0.62;
      ctx.beginPath();
      if (e.class === "monster") {
        ctx.moveTo(px, py - r - 1);
        ctx.lineTo(px + r + 1, py);
        ctx.lineTo(px, py + r + 1);
        ctx.lineTo(px - r - 1, py);
        ctx.closePath();
      } else if (e.class === "vehicle" || e.class === "item") ctx.rect(px - r, py - r, r * 2, r * 2);
      else ctx.arc(px, py, r, 0, Math.PI * 2);
      ctx.lineJoin = "round";
      if (hollow) {
        ctx.lineWidth = 3.5;
        ctx.strokeStyle = faint(look.ink, 0.7);
        ctx.stroke();
        ctx.lineWidth = 1.5;
        ctx.strokeStyle = colour;
        ctx.stroke();
      } else {
        ctx.fillStyle = colour;
        ctx.fill();
        ctx.lineWidth = e.class === "player" ? 2 : 1.25;
        ctx.strokeStyle = look.ink;
        ctx.stroke();
      }
      if (e.class === "player" && !away) {
        ctx.beginPath();
        ctx.arc(px, py, 2, 0, Math.PI * 2);
        ctx.fillStyle = look.ink;
        ctx.fill();
      }
      if (chosen) {
        ctx.beginPath();
        ctx.arc(px, py, r + 4, 0, Math.PI * 2);
        ctx.lineWidth = 2;
        ctx.strokeStyle = look.paper;
        ctx.stroke();
      }
      if (e.class === "player") {
        const text = away ? `${e.name ?? "player"}, seen ${age(s.now - e.left!)}` : (e.name ?? "player");
        ctx.font = `600 13px ${look.face}`;
        ctx.textBaseline = "middle";
        ctx.lineWidth = 3.5;
        ctx.strokeStyle = faint(look.ink, 0.9);
        ctx.strokeText(text, px + 12, py);
        ctx.fillStyle = look.paper;
        ctx.fillText(text, px + 12, py);
      }
      ctx.restore();
      this.hits.push({ x: px, y: py, r: Math.max(8, r + 3), hit: { type: "entity", item: e } });
    }
  }
}
