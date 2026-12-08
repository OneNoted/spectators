// Which tiles exist, which are loaded, and which to draw for a view.

import type { Api, TileRef } from "./api";
import { TILE, tileRange, type Camera, type Size } from "./camera";

export const UNKNOWN = 0xffff;
/** In a column's light: a monster could spawn on it, were it dark enough. */
export const FLOOR = 0x80;
/** What a column's light says, in words: "light 0, monsters can spawn at night". */
export function describeLight(light: number): string {
  const [block, sky] = [light & 15, (light >> 4) & 7];
  if (!(light & FLOOR) || block > 0) return `light ${block}`;
  return `light 0, monsters can spawn ${sky ? "at night" : "day and night"}`;
}
const HEADER = 16;
const CELLS = TILE * TILE;
/** Loaded tiles kept (each holds ~2 MB on the GPU and ~1.8 MB of readable data). */
const KEEP = 48;
const PARALLEL = 6;

export const key = (level: number, x: number, z: number): string => `${level}/${x}/${z}`;

/** A decoded tile: typed views over the server's raw layout. */
export class TileData {
  readonly block: Uint16Array;
  readonly height: Int16Array;
  readonly depth: Uint8Array;
  readonly biome: Uint8Array;
  /** Where a monster would stand on the column: block light (low four bits), half the sky light (next three), and `FLOOR`. */
  readonly light: Uint8Array;
  readonly seen: Uint32Array;
  constructor(buf: ArrayBuffer) {
    const head = new DataView(buf, 0, HEADER);
    if (buf.byteLength < HEADER + CELLS * 7 + 4096 || head.getUint32(0, false) !== 0x53505431 || head.getUint8(4) !== 2 || head.getUint16(6, true) !== TILE)
      throw new Error("not a map tile");
    let at = HEADER;
    this.block = new Uint16Array(buf, at, CELLS);
    this.height = new Int16Array(buf, (at += CELLS * 2), CELLS);
    this.depth = new Uint8Array(buf, (at += CELLS * 2), CELLS);
    this.biome = new Uint8Array(buf, (at += CELLS), CELLS);
    this.light = new Uint8Array(buf, (at += CELLS), CELLS);
    this.seen = new Uint32Array(buf, (at += CELLS), 1024);
  }
  /** Take in one chunk as the server sends a change (`cells`: 256 columns of block, height, depth, biome and light, layer by layer). */
  setChunk(cx: number, cz: number, cells: Uint8Array, seen: number): void {
    this.seen[cz * 32 + cx] = seen;
    if (cells.length !== 256 * 7) return;
    const view = new DataView(cells.buffer, cells.byteOffset, cells.byteLength);
    for (let z = 0; z < 16; z++) {
      for (let x = 0; x < 16; x++) {
        const [from, to] = [z * 16 + x, (cz * 16 + z) * TILE + cx * 16 + x];
        this.block[to] = view.getUint16(from * 2, true);
        this.height[to] = view.getInt16(512 + from * 2, true);
        this.depth[to] = cells[1024 + from]!;
        this.biome[to] = cells[1280 + from]!;
        this.light[to] = cells[1536 + from]!;
      }
    }
  }
  /** The texels of one chunk, as `texels` lays them out. */
  chunkTexels(cx: number, cz: number): Uint16Array {
    const out = new Uint16Array(256 * 4);
    for (let z = 0, o = 0; z < 16; z++) {
      for (let x = 0; x < 16; x++, o += 4) {
        const i = (cz * 16 + z) * TILE + cx * 16 + x;
        out[o] = this.block[i]!;
        out[o + 1] = this.height[i]! & 0xffff;
        out[o + 2] = this.depth[i]!;
        out[o + 3] = this.biome[i]! | (this.light[i]! << 8);
      }
    }
    return out;
  }
  /** One RGBA16UI texel per column: block, height bits, depth, and biome under light. */
  texels(): Uint16Array {
    const out = new Uint16Array(CELLS * 4);
    const height = new Uint16Array(this.height.buffer, this.height.byteOffset, CELLS);
    for (let i = 0, o = 0; i < CELLS; i++, o += 4) {
      out[o] = this.block[i]!;
      out[o + 1] = height[i]!;
      out[o + 2] = this.depth[i]!;
      out[o + 3] = this.biome[i]! | (this.light[i]! << 8);
    }
    return out;
  }
}

export interface Loaded<T> {
  level: number;
  x: number;
  z: number;
  version: number;
  data: TileData;
  gpu: T;
  used: number;
}

/** The tiles to draw for one level of detail, coarsest first, falling back to loaded ancestors. */
export function plan<T>(wanted: [number, number, number, number], level: number, maxLevel: number, exists: (k: string) => boolean, loaded: (k: string) => T | undefined): { draw: T[]; missing: [number, number, number][] } {
  const draw = new Map<string, T>();
  const order: [number, string][] = [];
  const missing: [number, number, number][] = [];
  const [x0, z0, x1, z1] = wanted;
  for (let z = z0; z <= z1; z++) {
    for (let x = x0; x <= x1; x++) {
      let [l, tx, tz] = [level, x, z];
      const here = exists(key(l, tx, tz));
      if (here && !loaded(key(l, tx, tz))) missing.push([l, tx, tz]);
      // A tile that isn't loaded yet (or doesn't exist at this level) shows its nearest loaded ancestor.
      for (; l <= maxLevel; l++, tx >>= 1, tz >>= 1) {
        const k = key(l, tx, tz);
        const t = loaded(k);
        if (t) {
          if (!draw.has(k)) {
            draw.set(k, t);
            order.push([l, k]);
          }
          break;
        }
        if (l === level && !here) break;
      }
    }
  }
  order.sort((a, b) => b[0] - a[0]);
  return { draw: order.map(([, k]) => draw.get(k)!), missing };
}

export class TileStore<T> {
  private index = new Map<string, number>();
  private tiles = new Map<string, Loaded<T>>();
  private loading = new Map<string, AbortController>();
  private clock = 0;
  maxLevel = 0;

  constructor(
    private api: Api,
    private upload: (data: TileData) => T,
    private release: (gpu: T) => void,
    private changed: () => void,
    /** A chunk of a loaded tile changed in place: bring what the GPU holds up to date. */
    private repaint: (tile: Loaded<T>, cx: number, cz: number) => void = () => {},
  ) {}
  /** Close-up tiles a change was told for while they weren't here to take it: fetched again at their next version. */
  private missed = new Set<string>();

  private scope: [string, string] = ["", ""];

  /** Switch world or dimension: forget everything and learn what exists. */
  async open(world: string, dim: string): Promise<void> {
    this.scope = [world, dim];
    for (const c of this.loading.values()) c.abort();
    this.loading.clear();
    for (const t of this.tiles.values()) this.release(t.gpu);
    this.tiles.clear();
    this.missed.clear();
    this.index.clear();
    this.maxLevel = 0;
    const { tiles } = await this.api.tiles(world, dim);
    if (this.scope[0] === world && this.scope[1] === dim) this.update(tiles);
  }
  /** Tiles that were written since: their loaded copies are refetched when next drawn. */
  update(refs: TileRef[]): void {
    for (const [level, x, z, version] of refs) {
      // a listing fetched before a live update must not roll a tile back
      this.index.set(key(level, x, z), Math.max(version, this.index.get(key(level, x, z)) ?? 0));
      // A close-up tile that took every change as it was told already is that version.
      const held = level === 0 ? this.tiles.get(key(0, x, z)) : undefined;
      if (held && !this.missed.has(key(0, x, z)) && !this.loading.has(key(0, x, z))) held.version = Math.max(held.version, version);
      this.maxLevel = Math.max(this.maxLevel, level);
    }
    this.changed();
  }
  /** A chunk changed (`cells`), or was only seen again: change the tile that holds it, if it is here. */
  patch(x: number, z: number, seen: number, cells: Uint8Array | null): void {
    const k = key(0, x >> 5, z >> 5);
    const tile = this.tiles.get(k);
    if (!tile || this.loading.has(k)) {
      this.missed.add(k);
      return;
    }
    const [cx, cz] = [x & 31, z & 31];
    tile.data.setChunk(cx, cz, cells ?? new Uint8Array(0), seen);
    this.repaint(tile, cx, cz);
    this.changed();
  }
  /** Changes may have been missed (the stream fell behind or was cut): no tile is trusted to be its next version. */
  distrust(): void {
    for (const k of this.tiles.keys()) this.missed.add(k);
  }
  /** A close-up tile that is loaded, for reading many columns of it at once. */
  closeUp(tx: number, tz: number): Loaded<T> | undefined {
    return this.tiles.get(key(0, tx, tz));
  }
  get count(): number {
    return this.index.size;
  }
  /** Level-0 tiles that exist, for fitting the view to the stored world. */
  extent(): [number, number, number, number] | null {
    let box: [number, number, number, number] | null = null;
    for (const k of this.index.keys()) {
      const [l, x, z] = k.split("/").map(Number) as [number, number, number];
      if (l !== 0) continue;
      const span = TILE;
      const b: [number, number, number, number] = [x * span, z * span, (x + 1) * span, (z + 1) * span];
      box = box ? [Math.min(box[0], b[0]), Math.min(box[1], b[1]), Math.max(box[2], b[2]), Math.max(box[3], b[3])] : b;
    }
    return box;
  }

  /** What to draw now; starts loading what's missing. */
  visible(camera: Camera, size: Size, level: number): Loaded<T>[] {
    // Never ask for more tiles than a screen can need: go coarser instead.
    let range = tileRange(camera, size, level);
    while ((range[2] - range[0] + 1) * (range[3] - range[1] + 1) > 64 && level < this.maxLevel) range = tileRange(camera, size, ++level);
    const now = ++this.clock;
    const { draw, missing } = plan(
      range,
      level,
      this.maxLevel,
      (k) => this.index.has(k),
      (k) => this.tiles.get(k),
    );
    for (const t of draw) {
      t.used = now;
      if (this.index.get(key(t.level, t.x, t.z)) !== t.version) missing.push([t.level, t.x, t.z]);
    }
    const [cx, cz] = [(range[0] + range[2]) / 2, (range[1] + range[3]) / 2];
    missing.sort((a, b) => Math.hypot(a[1] - cx, a[2] - cz) - Math.hypot(b[1] - cx, b[2] - cz));
    for (const [l, x, z] of missing) {
      if (this.loading.size >= PARALLEL) break;
      this.load(l, x, z);
    }
    return draw;
  }

  /** The finest loaded tile covering a block, for reading what's under the cursor. */
  at(x: number, z: number): { tile: Loaded<T>; index: number; chunk: number } | null {
    for (let level = 0; level <= this.maxLevel; level++) {
      const span = TILE * 2 ** level;
      const [tx, tz] = [Math.floor(x / span), Math.floor(z / span)];
      const tile = this.tiles.get(key(level, tx, tz));
      if (!tile) continue;
      const [px, pz] = [Math.floor((x - tx * span) / 2 ** level), Math.floor((z - tz * span) / 2 ** level)];
      return { tile, index: pz * TILE + px, chunk: (pz >> 4) * 32 + (px >> 4) };
    }
    return null;
  }

  private load(level: number, x: number, z: number): void {
    const k = key(level, x, z);
    const version = this.index.get(k);
    if (version === undefined || this.loading.has(k)) return;
    const abort = new AbortController();
    this.loading.set(k, abort);
    this.missed.delete(k); // what is told while it loads is missed again
    const [world, dim] = this.scope;
    this.api
      .tile(world, dim, [level, x, z, version], abort.signal)
      .then((buf) => {
        if (abort.signal.aborted) return;
        const data = new TileData(buf);
        const old = this.tiles.get(k);
        if (old) this.release(old.gpu);
        this.tiles.set(k, { level, x, z, version, data, gpu: this.upload(data), used: this.clock });
        this.evict();
        this.changed();
      })
      .catch((e: unknown) => {
        if (!abort.signal.aborted) console.warn(String(e));
      })
      .finally(() => {
        if (this.loading.get(k) === abort) this.loading.delete(k);
      });
  }
  private evict(): void {
    if (this.tiles.size <= KEEP) return;
    // never a tile the current frame is drawing: a big screen may need more than KEEP at once
    const idle = [...this.tiles.entries()].filter(([, t]) => t.used < this.clock).sort((a, b) => a[1].used - b[1].used);
    const oldest = idle.slice(0, this.tiles.size - KEEP);
    for (const [k, t] of oldest) {
      this.release(t.gpu);
      this.tiles.delete(k);
    }
  }
}
