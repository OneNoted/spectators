// The map server's HTTP API (see src/map/http.rs).

import type { EntityDelta } from "./entities";
import type { Activity } from "./activity";
import type { Status, Surface } from "./project";

export interface Dimension {
  id: string;
  name: string;
  min_y: number;
  height: number;
  chunks: number;
}
export interface World {
  id: string;
  current: boolean;
  seed_known: boolean;
  dimensions: Dimension[];
}
export interface StructureSet {
  name: string;
  dimension: string;
  spacing: number;
  separation: number;
}
/** What the archive couldn't keep since the server started. */
export interface ArchiveHealth {
  /** Chunk writes dropped because the write queue was full: missing until the player loads them again. */
  dropped: number;
  /** Failed writes; these stay queued and are retried. */
  write_errors: number;
  pending_bytes: number;
}
export interface Info {
  version: string;
  archive: ArchiveHealth;
  worlds: World[];
  kinds: string[];
  structures: string[];
  sets: StructureSet[];
  can_edit: boolean;
  /** The address spectators join in Minecraft, if the map is to say so. */
  join: string | null;
  /** Where a player's head comes from, with `{uuid}` where their id goes. */
  heads: string | null;
  /** Whether the site reports on a project (`/api/status`). */
  status?: boolean;
  /** Where pictures of the game's items are, with `{name}` in it, if the site has them. */
  items?: string | null;
  /** Whether it says what the subjects are doing (`/api/activity`). */
  activity?: boolean;
  /** Whether the site has a 3D viewer of its own (`view/#<subject>`, see the README). */
  viewer?: boolean;
}
export interface Blocks {
  names: string[];
  counts: number[];
}
export interface Biome {
  name: string;
  grass: string;
  foliage: string;
  water: string;
}
/** `[level, x, z, version]` */
export type TileRef = [number, number, number, number];
export interface Structure {
  kind: string;
  x: number;
  y: number;
  z: number;
  chunks: number;
  detail: string;
}
export interface Cell {
  cx: number;
  cz: number;
  known: number;
  total: number;
  found: boolean;
  candidate: [number, number] | null;
  candidate_known: boolean | null;
}
export interface Grid {
  spacing: number;
  separation: number;
  cells: Cell[];
}
export interface Marker {
  id: number;
  x: number;
  y: number | null;
  z: number;
  label: string;
  color: string;
  note: string;
}
export type MarkerDraft = Omit<Marker, "id">;
export interface Subject {
  world: string;
  dimension: string;
  name: string;
  /** Their profile id, while they are live. */
  uuid?: string;
  x: number;
  y: number;
  z: number;
  yaw: number;
  live: boolean;
}

/** A container as a subject last saw it: `[item, count]` in all, the most first. */
export interface Stored {
  dimension: string;
  x: number;
  y: number;
  z: number;
  /** The other half of a double chest. */
  also: [number, number, number] | null;
  block: string;
  /** Set for an ender chest: its contents belong to this player, wherever it was opened. */
  owner: string | null;
  title: string | null;
  /** Unix seconds. */
  seen: number;
  by: string;
  slots: number;
  used: number;
  items: [string, number][];
  /** What is inside the shulker boxes and bundles among them. */
  packed: [string, number][];
}
/** Animals of one kind as a feed last saw them together. */
export interface Herd {
  dimension: string;
  kind: string;
  at: [x: number, y: number, z: number];
  count: number;
  /** Unix seconds. */
  seen: number;
}
/** What a subject has on it right now. */
export interface Carried {
  name: string;
  world: string;
  items: [string, number][];
}

/** Whether the page hears the server: live, or silent for too long (and whether the device says it is offline). */
export type Link = "live" | "lost" | "offline";
/** Silence that means the connection is dead: the server says something every two seconds. */
const SILENCE = 6000;

export class Api {
  constructor(
    private base = "",
    private token: string | null = null,
  ) {}

  private async json<T>(path: string, init?: RequestInit): Promise<T> {
    const headers = new Headers(init?.headers);
    if (this.token) headers.set("Authorization", `Bearer ${this.token}`);
    if (init?.body) headers.set("Content-Type", "application/json");
    const r = await fetch(this.base + path, { ...init, headers });
    if (!r.ok) throw new Error(`${r.status} ${(await r.text()).slice(0, 200) || r.statusText}`);
    return r.status === 204 ? (undefined as T) : ((await r.json()) as T);
  }
  private dim(world: string, dim: string): string {
    return `/api/w/${encodeURIComponent(world)}/${encodeURIComponent(dim)}`;
  }

  setToken(token: string | null): void {
    this.token = token;
  }
  info = () => this.json<Info>("/api/info");
  blocks = () => this.json<Blocks>("/api/blocks");
  biomes = (world: string) => this.json<Biome[]>(`/api/w/${encodeURIComponent(world)}/biomes`);
  async palette(): Promise<Uint8Array> {
    const r = await fetch(this.base + "/api/palette");
    if (!r.ok) throw new Error(`palette: ${r.status}`);
    return new Uint8Array(await r.arrayBuffer());
  }
  tiles = (world: string, dim: string) => this.json<{ tiles: TileRef[] }>(`${this.dim(world, dim)}/tiles`);
  status = () => this.json<Status>("/api/status");
  surface = () => this.json<Surface>("/api/status/surface");
  activity = () => this.json<Activity>("/api/activity");
  async tile(world: string, dim: string, [level, x, z, version]: TileRef, signal?: AbortSignal): Promise<ArrayBuffer> {
    const r = await fetch(`${this.base}${this.dim(world, dim)}/tile/${level}/${x}/${z}?v=${version}`, { signal });
    if (!r.ok) throw new Error(`tile ${level}/${x}/${z}: ${r.status}`);
    return r.arrayBuffer();
  }
  structures = (world: string, dim: string, near: [number, number], limit = 2000) =>
    this.json<Structure[]>(`${this.dim(world, dim)}/structures?near=${Math.round(near[0])},${Math.round(near[1])}&limit=${limit}`);
  grid = (world: string, dim: string, set: string, bbox: [number, number, number, number]) =>
    this.json<Grid>(`${this.dim(world, dim)}/grid?set=${encodeURIComponent(set)}&bbox=${bbox.join(",")}`);
  explore = (world: string, dim: string, set: string, near: [number, number], limit = 30) =>
    this.json<Grid>(`${this.dim(world, dim)}/explore?set=${encodeURIComponent(set)}&near=${Math.round(near[0])},${Math.round(near[1])}&limit=${limit}`);
  markers = (world: string, dim: string) => this.json<Marker[]>(`${this.dim(world, dim)}/markers`);
  herds = (world: string) => this.json<Herd[]>(`/api/w/${encodeURIComponent(world)}/herds`);
  containers = (world: string) => this.json<Stored[]>(`/api/w/${encodeURIComponent(world)}/containers`);
  carried = (world: string) => this.json<Carried[]>(`/api/w/${encodeURIComponent(world)}/carried`);
  addMarker = (world: string, dim: string, m: MarkerDraft) =>
    this.json<Marker>(`${this.dim(world, dim)}/markers`, { method: "POST", body: JSON.stringify(m) });
  saveMarker = (m: Marker) => this.json<Marker>(`/api/markers/${m.id}`, { method: "PUT", body: JSON.stringify(m) });
  deleteMarker = (id: number) => this.json<void>(`/api/markers/${id}`, { method: "DELETE" });

  /** Live updates: where the players are, who and what they see, and which tiles or markers changed. */
  events(on: {
    subjects(s: Subject[]): void;
    /** `null` when a stream starts: it introduces everyone again, so forget who was known. */
    entities(e: EntityDelta | null): void;
    tiles(e: { world: string; dimension: string; tiles: TileRef[] }): void;
    /** One chunk as it is now: its columns in base64, or only when it was last seen. */
    chunk(e: { world: string; dimension: string; x: number; z: number; seen: number; cells: string | null }): void;
    markers(e: { world: string; dimension: string }): void; containers(): void; carried(list: Carried[]): void;
    archive(e: ArchiveHealth): void;
    status(s: Status): void;
    activity(a: Activity): void;
    resync(): void;
    /** Once a second: whether the stream is alive, and how long ago (ms) anything was last heard. */
    link?(state: Link, silent: number): void;
  }): { close(): void } {
    // An EventSource gives up for good when a reconnect is answered with anything but a stream
    // (the server restarting behind a proxy, a sign-in that ran out), and a phone may put the
    // connection to sleep without a word. So the page keeps its own watch: the server says
    // something at least every two seconds, and silence means a new connection.
    let es: EventSource | null = null;
    let [heard, opened, wait, timer, closed] = [performance.now(), false, 500, 0, false];
    const said = <T>(f: (v: T) => void) => (e: Event): void => {
      heard = performance.now();
      const data = (e as MessageEvent<string>).data;
      f(data ? (JSON.parse(data) as T) : (undefined as T));
    };
    const connect = (): void => {
      clearTimeout(timer);
      es?.close();
      if (closed) return;
      const next = (es = new EventSource(this.base + "/api/events"));
      next.addEventListener("subjects", said<Subject[]>(on.subjects));
      next.addEventListener("entities", said<EntityDelta>(on.entities));
      next.addEventListener("tiles", said(on.tiles));
      next.addEventListener("chunk", said(on.chunk));
      next.addEventListener("markers", said(on.markers));
      next.addEventListener("containers", said(() => on.containers()));
      next.addEventListener("carried", said<Carried[]>(on.carried));
      next.addEventListener("archive", said<ArchiveHealth>(on.archive));
      next.addEventListener("status", said<Status>(on.status));
      next.addEventListener("activity", said<Activity>(on.activity));
      next.addEventListener("beat", said(() => {}));
      // we fell behind (or the connection dropped and came back): some updates were missed
      next.addEventListener("resync", said(() => on.resync()));
      next.addEventListener("open", () => {
        heard = performance.now();
        wait = 500;
        on.entities(null);
        if (opened) on.resync();
        opened = true;
      });
      next.addEventListener("error", () => {
        // the browser retries by itself unless it has given up
        if (next === es && next.readyState === EventSource.CLOSED) again();
      });
    };
    const again = (): void => {
      clearTimeout(timer);
      timer = window.setTimeout(connect, wait);
      wait = Math.min(wait * 2, 5000);
    };
    const silent = (): number => performance.now() - heard;
    const watch = window.setInterval(() => {
      if (silent() > SILENCE && !timer) connect(), (timer = window.setTimeout(() => (timer = 0), wait)), (wait = Math.min(wait * 2, 5000));
      on.link?.(silent() < 3500 ? "live" : navigator.onLine === false ? "offline" : "lost", silent());
    }, 1000);
    // back from sleep, another tab or a dead spot: don't wait for the watch
    const back = (): void => {
      if (document.visibilityState === "visible" && silent() > 2500) connect();
    };
    document.addEventListener("visibilitychange", back);
    window.addEventListener("online", back);
    window.addEventListener("pageshow", back);
    connect();
    return {
      close() {
        closed = true;
        clearInterval(watch);
        clearTimeout(timer);
        document.removeEventListener("visibilitychange", back);
        window.removeEventListener("online", back);
        window.removeEventListener("pageshow", back);
        es?.close();
      },
    };
  }
}
