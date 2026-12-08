// The map page: state, input and the panels around the map.

import { chip, doingDetails, strokes, wording, type Activity, type Doing } from "./activity";
import { Api, type ArchiveHealth, type Biome, type Blocks, type Carried, type Cell, type Herd, type Grid, type Info, type Marker, type Stored, type Structure, type Subject, type World } from "./api";
import { age, bounds, clampScale, formatHash, levelFor, parseHash, scaleBar, TILE, toScreen, toWorld, zoomAt, type Camera, type Size } from "./camera";
import { Entities, Glides, type Entity } from "./entities";
import { Renderer, type GpuTile, type Layer } from "./gl";
import { mobSkin } from "./mobs";
import { glyphPath, headUrl, label, Overlay, restyle, sealColour, useHeads, type Hit } from "./overlay";
import { designPixels, percent, projectPanel, rgb, share, type Status, type Surface } from "./project";
import { FLY_SPEED, FlyKeys, flown, keyField, typing } from "./fly";
import { useItems } from "./icons";
import { behind, eye, NO_TARGET, pan, project, Relief, towards, type Orbit, type Region, type ReliefMode } from "./relief";
import { describeLight, TileStore, UNKNOWN } from "./tiles";

const $ = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;
const el = <K extends keyof HTMLElementTagNameMap>(tag: K, props: Partial<HTMLElementTagNameMap[K]> = {}, children: (Node | string)[] = []): HTMLElementTagNameMap[K] => {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
};
const fmt = (n: number): string => Math.round(n).toLocaleString("en-US");
/** A kind's name as it is written on the page: "ancient city" is "Ancient city". */
const sentence = (text: string): string => text.charAt(0).toUpperCase() + text.slice(1);
const named = (kind: string): string => sentence(label(kind));
const BANNERS = ["#ff6b6b", "#f0932b", "#f4c542", "#4cb46a", "#6aa5ff", "#a583f0", "#f4f5f7", "#0f1114"];
/** A choice the viewer made, kept in this browser. Storage may be off (a private window, an embed). */
const recall = (key: string): string | null => {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
};
const remember = (key: string, value: string): void => {
  try {
    localStorage.setItem(key, value);
  } catch {
    // nothing to keep it in
  }
};

// ---------------------------------------------------------------- theme

/** The ground: dark, light, or whichever the system asks for ("auto"). The page ships dark, so
 * that is what shows until a viewer chooses otherwise; the choice is kept in their browser. */
type Theme = "dark" | "light" | "auto";
const chosen = recall("spectators.theme");
// "system" is what "auto" was called before
let theme: Theme = chosen === "system" ? "auto" : ((["dark", "light", "auto"] as const).find((t) => t === chosen) ?? "dark");
/** Called with the theme in place: the marks on the map take their colours from it. */
let themed = (): void => restyle();
function applyTheme(): void {
  document.documentElement.dataset.theme = theme;
  themed();
}
applyTheme();
matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => themed());
// a site's own theme and its typeface arrive after the page
addEventListener("load", () => themed());
void document.fonts?.ready.then(() => themed());
for (const r of document.querySelectorAll<HTMLInputElement>('input[name="theme"]')) {
  r.checked = r.value === theme;
  r.onchange = () => {
    theme = r.value as Theme;
    remember("spectators.theme", theme);
    applyTheme();
  };
}

const params = new URLSearchParams(location.search);
const embedded = params.has("embed");
const api = new Api("", params.get("token") ?? recall("spectators.token"));

const mapEl = $<HTMLDivElement>("map");
const notice = $<HTMLDivElement>("notice");
let renderer: Renderer;
try {
  renderer = new Renderer($<HTMLCanvasElement>("terrain"));
} catch (e) {
  notice.replaceChildren(el("h2", { textContent: "The map can't be drawn here" }), el("p", { textContent: e instanceof Error ? e.message : String(e) }));
  notice.hidden = false;
  throw e;
}
const overlay = new Overlay($<HTMLCanvasElement>("overlay"));

// ---------------------------------------------------------------- state

let info: Info | null = null;
let blocks: Blocks | null = null;
let stateBlock: Uint16Array | null = null;
let biomes: Biome[] = [];
let world: World | null = null;
let dim = "";
let camera: Camera = { x: 0, z: 0, scale: 1 };
let size: Size = { w: 1, h: 1 };
let structures: Structure[] = [];
let markers: Marker[] = [];
let subjects: Subject[] = [];
let subject: Subject | null = null;
const entities = new Entities();
let showPlayers = true;
let showMonsters = true;
let showCreatures = true;
let showThings = true;
/** Whether what is in the caves under the surface is drawn (faint, from close up) or left out. */
let showBelow = true;
/** What the subjects found in the containers they opened, in every dimension of this world, and what they carry. */
let stored: Stored[] = [];
let carried: Carried[] = [];
let showContainers = true;
/** The containers that hold what the search box asks for, with how many. */
let holding: Map<Stored, number> | null = null;
/** Who the last `subjects` event listed, to tell when the people in the list change. */
let people = "";
let grid: Grid | null = null;
let exploreSet = "";
let exploreList: Cell[] = [];
let exploreSpacing = 34;
const hiddenKinds = new Set<string>();
let showPlaces = true;
let chunkGrid = false;
let follow = params.has("follow");
let hover: [number, number] | null = null;
let selected: Hit | null = null;
type Tab = "found" | "pins" | "explore" | "project";
/** What the site reports about a project, if it does. */
let status: Status | null = null;
let showAreas = true;
/** What the subjects are doing right now, if the site says. */
let activity: Activity | null = null;
let activityWords = "";
let activityHeard = 0;
/** After this long without a word, what the subjects were doing is no longer what they are doing:
 * the writer says it again every second, so a few missed are a writer or a line that went quiet. */
const ACTIVITY_STALE_MS = 4_000;
let showRoutes = true;
const doingHere = (): Doing[] => (activity?.subjects ?? []).filter((d) => d?.name && (!d.world || d.world === world?.id) && (!d.dimension || d.dimension.replace(/[:/]/g, "_") === dim));
const doingOf = (name: string): Doing | undefined => (activity?.subjects ?? []).find((d) => d?.name?.toLowerCase() === name.toLowerCase());
let tab = "found" as Tab;
let query = "";
let fitted = false;
let dirty = true;
const pin = (() => {
  const m = /^(-?\d+),(-?\d+)(?:,(.*))?$/.exec(params.get("pin") ?? "");
  return m ? { x: Number(m[1]), z: Number(m[2]), label: m[3] ?? "" } : null;
})();

const invalidate = (): void => {
  dirty = true;
};
themed = () => {
  restyle();
  colourRelief();
  invalidate();
};
const tiles = new TileStore<GpuTile>(
  api,
  renderer.upload,
  renderer.release,
  () => {
    regionStale = true;
    invalidate();
  },
  renderer.patch,
);

// ---------------------------------------------------------------- drawing

/** How many blocks under the surface something is: 0 on it, above it, or where the surface isn't known. */
function below(e: { x: number; y: number; z: number }): number {
  const hit = tiles.at(Math.floor(e.x), Math.floor(e.z));
  if (!hit) return 0;
  const { data } = hit.tile;
  const state = data.block[hit.index]!;
  if (state === UNKNOWN) return 0;
  // The surface is the top of whatever is highest, and under water the bed counts. Under a tree
  // that is its crown, so there only something far down is surely in a cave.
  const top = blocks && stateBlock ? (blocks.names[stateBlock[state] ?? 0] ?? "") : "";
  const slack = /leaves|log|wood|stem|wart|roots|bamboo|vine/.test(top) ? 36 : 4;
  const depth = Math.floor(data.height[hit.index]! - data.depth[hit.index]! - e.y);
  return depth >= slack ? depth : 0;
}
const wanted = (e: Entity): boolean => {
  if (e.class === "player") return showPlayers;
  const shown = e.class === "monster" ? showMonsters : e.class === "creature" ? showCreatures : showThings;
  return shown && (showBelow || below(e) === 0);
};
let drawn = 0;
let gliding = false;
/** Only what is drawn over the land changed (someone moved): the land itself is not drawn again. */
let overlayDirty = false;
const touch = (): void => {
  overlayDirty = true;
};
/** Where the watched players are shown between two reports. */
const glides = new Glides();
const shown = (list: Subject[], t: number): Subject[] =>
  list.map((s) => {
    const at = glides.at(s.name, t);
    return at ? { ...s, x: at[0], y: at[1], z: at[2], yaw: at[3] } : s;
  });
/** Where a subject's marker is right now, if it has one here: its lines start and end there. */
function standing(name: string, t: number): [number, number, number] | null {
  const s = subjects.find((s) => s.live && s.name.toLowerCase() === name.toLowerCase() && s.world === world?.id && s.dimension === dim);
  if (!s) return null;
  const at = glides.at(s.name, t);
  return at ? [at[0], at[1], at[2]] : [s.x, s.y, s.z];
}
function frame(): void {
  requestAnimationFrame(frame);
  // While someone moves, only the overlay is redrawn, twenty times a second, and once more after
  // the last of them has arrived. The terrain under it stays as it was drawn.
  const t = performance.now();
  if (keys.moving && !dialog.open) keyStep(t);
  else keyed = 0;
  const moving = entities.moving(t) || glides.moving(t);
  gliding ||= moving;
  if (!dirty && !overlayDirty && !(gliding && t - drawn >= 33)) return;
  overlayDirty = false;
  gliding = moving;
  drawn = t;
  const dpr = window.devicePixelRatio || 1;
  if (view3d) {
    dirty = false;
    drawRelief(t, dpr);
    return;
  }
  if (dirty) {
    renderer.resize(size, dpr);
    const level = levelFor(camera.scale, dpr, tiles.maxLevel);
    renderer.draw(camera, size, tiles.visible(camera, size, level));
  }
  dirty = false;
  overlay.draw({
    camera,
    size,
    dpr,
    structures: showPlaces ? structures : [],
    hiddenKinds,
    markers: showPlaces ? markers : [],
    subjects: shown(subjects.filter((s) => s.world === world?.id && s.dimension === dim), t),
    entities: world ? entities.in(world.id, dim, t).filter(wanted) : [],
    below,
    strokes: showRoutes ? doingHere().flatMap((d) => strokes(d, (x, _y, z) => toScreen(camera, size, x, z), () => 0, standing(d.name, t))) : [],
    design: showDesign && designImage && surface && sameDimension(surface.dimension) && (!surface.world || surface.world === world?.id) ? { image: designImage, x0: surface.x0, z0: surface.z0 } : null,
    areas: showAreas && world ? (status?.areas ?? []).filter((a) => Array.isArray(a?.box) && a.box.length === 4 && (!a.world || a.world === world!.id) && (!a.dimension || a.dimension.replace(/[:/]/g, "_") === dim)) : [],
    containers: showContainers ? stored.filter((c) => !c.owner && c.dimension === dim) : [],
    holding,
    now: Date.now() / 1000,
    grid,
    chunkGrid,
    hover,
    selected,
    pin,
  });
  const bar = scaleBar(camera.scale, 120);
  ($("bar").firstElementChild as HTMLElement).style.width = `${bar.px}px`;
  ($("bar").lastElementChild as HTMLElement).textContent = `${fmt(bar.blocks)} blocks`;
}

// ---------------------------------------------------------------- the land in three dimensions

let relief: Relief | null = null;
let view3d = false;
let orbit: Orbit = { yaw: 0.6, pitch: 0.7, distance: 180 };
let paletteData: Uint8Array | null = null;
/** A project's target surface, and the version of it the status last named. */
let surface: Surface | null = null;
let surfaceVersion = "";
/** The project's design from above, a pixel a column, and whether the flat map shows it. */
let designImage: HTMLCanvasElement | null = null;
let showDesign = false;
let region: Region | null = null;
let regionKey = "";
let regionAt = 0;
let regionStale = false;
let regionTimer = 0;
/** What the last drawing of the land was of, and the eye's matrix it left. */
let reliefDrawn = "";
let reliefView: Float32Array | null = null;
/** The height of the ground looked at: the point the eye turns around. */
let lookY = 64;
/** While following someone: how far the viewer has turned the eye from straight behind them. */
let followTurn = 0;
/** The keys that move the camera, on the flat map and in 3D. */
const keys = new FlyKeys();
/** Where the keyboard is while the map is steered with a mouse (see `keyField`). */
const keyTrap = keyField(mapEl);
const steer = (): void => keyTrap.focus({ preventScroll: true });
/** When the keys last moved the camera, to know how long ago that was. */
let keyed = 0;
/** In 3D: the eye has been flown, so its height is its own and no longer the ground's under it. */
let flying = false;
let followKey = "";

/** A colour of the page's styles as the shader wants it. */
function rgbOf(variable: string, fallback: [number, number, number]): [number, number, number] {
  const probe = document.body.appendChild(document.createElement("span"));
  probe.style.color = `var(${variable})`;
  const parts = getComputedStyle(probe).color.match(/[\d.]+/g)?.map(Number) ?? [];
  probe.remove();
  if (parts.length < 3) return fallback;
  const [r, g, b] = parts as [number, number, number];
  // `rgb()` counts to 255, `color(srgb …)` to one
  return r > 1 || g > 1 || b > 1 ? [r / 255, g / 255, b / 255] : [r, g, b];
}
function colourRelief(): void {
  if (!relief) return;
  relief.hot = rgbOf("--mark-player", relief.hot);
  relief.cool = rgbOf("--key", relief.cool);
  relief.sky = rgbOf("--map-void", relief.sky);
}
const sameDimension = (d: string | undefined): boolean => !d || d.replace(/[:/]/g, "_") === dim;
/** The columns around the point looked at, from the tiles that are loaded, with the project's target where it has one. */
function buildRegion(n: number): Region {
  const [x0, z0] = [Math.floor(camera.x / 16) * 16 - n / 2, Math.floor(camera.z / 16) * 16 - n / 2];
  const cells = new Uint16Array(n * n * 4);
  const target = new Int16Array(n * n * 4);
  for (let i = 0; i < target.length; i += 4) target[i] = NO_TARGET;
  const colours = new Uint8Array(256 * 4);
  // Whole runs of columns from the close-up tiles, a tile at a time; where one isn't loaded yet,
  // column by column from whatever coarser tile covers it.
  for (let tz = z0 >> 9; tz <= (z0 + n - 1) >> 9; tz++) {
    for (let tx = x0 >> 9; tx <= (x0 + n - 1) >> 9; tx++) {
      const [ax, az] = [Math.max(x0, tx * TILE), Math.max(z0, tz * TILE)];
      const [bx, bz] = [Math.min(x0 + n, (tx + 1) * TILE), Math.min(z0 + n, (tz + 1) * TILE)];
      const tile = tiles.closeUp(tx, tz);
      for (let z = az; z < bz; z++) {
        let o = ((z - z0) * n + (ax - x0)) * 4;
        if (tile) {
          const { block, height, depth, biome, light } = tile.data;
          for (let i = (z - tz * TILE) * TILE + (ax - tx * TILE), end = i + (bx - ax); i < end; i++, o += 4) {
            cells[o] = block[i]!;
            cells[o + 1] = height[i]! & 0xffff;
            cells[o + 2] = depth[i]!;
            cells[o + 3] = biome[i]! | (light[i]! << 8);
          }
          continue;
        }
        for (let x = ax; x < bx; x++, o += 4) {
          const hit = tiles.at(x, z);
          if (!hit) {
            cells[o] = UNKNOWN;
            continue;
          }
          const { data } = hit.tile;
          cells[o] = data.block[hit.index]!;
          cells[o + 1] = data.height[hit.index]! & 0xffff;
          cells[o + 2] = data.depth[hit.index]!;
          cells[o + 3] = data.biome[hit.index]! | (data.light[hit.index]! << 8);
        }
      }
    }
  }
  if (surface && showAreas && sameDimension(surface.dimension) && (!surface.world || surface.world === world?.id)) {
    for (let iz = 0; iz < n; iz++) {
      const [row, tops, cover] = [surface.rows[z0 + iz - surface.z0], surface.tops?.[z0 + iz - surface.z0], surface.cover?.[z0 + iz - surface.z0]];
      if (!row) continue;
      for (let ix = 0; ix < n; ix++) {
        const [at, o] = [x0 + ix - surface.x0, (iz * n + ix) * 4];
        const y = row[at];
        if (typeof y !== "number") continue;
        target[o] = y;
        target[o + 1] = tops?.[at] ?? y;
        target[o + 2] = cover?.[at] ?? -1;
      }
    }
    (surface.colours ?? []).slice(0, 256).forEach((c, i) => colours.set([...rgb(c), 255], i * 4));
  }
  const centre = ((n / 2) * n + n / 2) * 4;
  if (cells[centre] !== UNKNOWN && !following() && !flying) {
    const h = (cells[centre + 1]! << 16) >> 16;
    lookY += (h - lookY) * (region ? 0.25 : 1);
  }
  return { x0, z0, n, cells, target, colours };
}
/** The y of the ground's top block at a column, from the loaded tiles. */
function heightAt(x: number, z: number): number | null {
  const hit = tiles.at(Math.floor(x), Math.floor(z));
  return hit && hit.tile.data.block[hit.index] !== UNKNOWN ? hit.tile.data.height[hit.index]! : null;
}
/** Take in what the subjects are doing. The lines are drawn again; the words only when they changed. */
function showActivity(next: Activity | null): void {
  activity = next && typeof next === "object" ? next : null;
  activityHeard = performance.now();
  $("tab-project").hidden = !status && !activity?.subjects?.length;
  $("opt-routes-row").hidden = !activity?.subjects?.length;
  const words = wording(activity);
  if (words !== activityWords) {
    activityWords = words;
    if (tab === "project") renderPanel();
    if (selected?.type === "subject") select(selected);
  }
  touch();
}
/** The subject the 3D view follows, if it does. */
const following = (): Subject | null => (view3d && follow && subject?.live && subject.world === world?.id && subject.dimension === dim ? subject : null);
/** Whom to follow: a button per subject here, and one to let go. */
function renderFollow(): void {
  const here = subjects.filter((s) => s.live && s.world === world?.id && s.dimension === dim);
  const bar = $("relief-follow");
  const now = following();
  // only when who is here, or who is followed, changed: it is asked for with every drawing
  const key = [view3d, now?.name, ...here.map((s) => s.name)].join("\t");
  if (key === followKey) return;
  followKey = key;
  bar.hidden = !view3d || !here.length || embedded;
  if (bar.hidden) return;
  const button = (label: string, chosen: boolean, press: () => void): HTMLElement => {
    const b = el("button", { type: "button", textContent: label });
    b.setAttribute("aria-selected", String(chosen));
    b.onclick = press;
    return b;
  };
  bar.replaceChildren(
    button("Free", !now, () => setFollow(false)),
    ...here.map((s) =>
      button(s.name, now?.name === s.name, () => {
        subject = s;
        followTurn = 0;
        setFollow(true);
      }),
    ),
  );
}
function drawRelief(t: number, dpr: number): void {
  if (!relief) return;
  renderFollow();
  // Following: the eye glides to behind them and turns as they turn, between the reports of where they are.
  const whom = following();
  if (whom) {
    const want = behind(whom.yaw) + followTurn;
    const [dx, dz, dy, turn] = [whom.x - camera.x, whom.z - camera.z, whom.y + 1 - lookY, towards(orbit.yaw, want, 1) - orbit.yaw];
    const far = Math.hypot(dx, dz) > 96; // a teleport, or just chosen from far away: no glide across the world
    const step = far ? 1 : 0.14;
    camera = { ...camera, x: camera.x + dx * step, z: camera.z + dz * step };
    lookY += dy * step;
    orbit = { ...orbit, yaw: towards(orbit.yaw, want, far ? 1 : 0.08) };
    if (Math.abs(dx) + Math.abs(dz) + Math.abs(dy) > 0.05 || Math.abs(turn) > 0.01) invalidate();
  }
  const n = narrow.matches ? 192 : 320;
  // the close-up tiles around the point looked at, whatever the flat map's zoom would ask for
  tiles.visible({ x: camera.x, z: camera.z, scale: 1 }, { w: n, h: n }, 0);
  const key = [dim, Math.floor(camera.x / 16), Math.floor(camera.z / 16), n, surfaceVersion, showAreas].join("|");
  if (!region || key !== regionKey || (regionStale && t - regionAt > 300)) {
    region = buildRegion(n);
    relief.upload(region);
    [regionKey, regionAt, regionStale] = [key, t, false];
  }
  // The land is drawn again only when it, or the eye, changed: people walking about move their
  // marks, not a million triangles.
  const drawing = [camera.x, camera.z, lookY, orbit.yaw, orbit.pitch, orbit.distance, size.w, size.h, dpr, regionAt, relief.mode, relief.hot, relief.cool, relief.sky].join();
  if (drawing !== reliefDrawn || !reliefView) {
    reliefView = relief.draw(orbit, size, dpr, [region.x0 - camera.x, -lookY, region.z0 - camera.z]);
    reliefDrawn = drawing;
  }
  const view = reliefView;
  const marks = [];
  const here = (p: { world: string; dimension: string }): boolean => p.world === world?.id && p.dimension === dim;
  for (const s of shown(subjects.filter(here), t)) {
    const at = project(view, size, s.x - camera.x, s.y + 2.6 - lookY, s.z - camera.z);
    if (at) marks.push({ px: at[0], py: at[1] - 14, name: s.name, uuid: s.uuid, subject: true, live: s.live });
  }
  for (const e of showPlayers && world ? entities.in(world.id, dim, t).filter((e) => e.class === "player") : []) {
    const at = project(view, size, e.x - camera.x, e.y + 2.6 - lookY, e.z - camera.z);
    if (at) marks.push({ px: at[0], py: at[1] - 11, name: e.name, uuid: e.uuid, subject: false, live: e.left === null });
  }
  // the creatures around the point looked at, as dots
  for (const e of world ? entities.in(world.id, dim, t) : []) {
    if ((e.class !== "monster" && e.class !== "creature") || !wanted(e) || Math.hypot(e.x - camera.x, e.z - camera.z) > 64) continue;
    const at = project(view, size, e.x - camera.x, e.y + 1 - lookY, e.z - camera.z);
    if (at) marks.push({ px: at[0], py: at[1], name: null, subject: false, live: true, creature: e.class === "monster" ? ("monster" as const) : ("animal" as const) });
  }
  // routes and work areas lie on the land: each point at its own height
  const lines = showRoutes
    ? doingHere().flatMap((d) => strokes(d, (x, y, z) => project(view, size, x - camera.x, y - lookY, z - camera.z), (x, z) => heightAt(x, z) ?? lookY, standing(d.name, t)))
    : [];
  overlay.marks(size, dpr, lines, marks);
  // Tiles arrive one by one and blocks change: the land is taken in again a little later, not
  // by drawing every frame until then.
  if (regionStale && !regionTimer) {
    regionTimer = window.setTimeout(() => {
      regionTimer = 0;
      invalidate();
    }, 300);
  }
}
/** A site with a viewer of its own has the world in real blocks: that is its 3D, opened where the
 * map is looking, with a camera that needs nobody to follow. The land as columns is then the
 * project's view, there when a project says where the land is heading. */
function realView(): void {
  const real = $<HTMLAnchorElement>("view-real");
  const has = !!info?.viewer && !embedded;
  real.hidden = !has;
  if (!real.getAttribute("href")) real.href = "view/";
  $("view-relief").hidden = has && !surface && !view3d;
  $("view-relief").querySelector("span")!.textContent = has ? "Project" : "3D";
  if (!has) return;
  $("view-relief").title = "The project in three dimensions: the land now, what is still to cut, and where it is heading";
  real.onclick = () => {
    if (!world) return;
    // from above the middle of the map, looking north and down at it
    const ground = heightAt(camera.x, camera.z) ?? 64;
    real.href = `view/?world=${encodeURIComponent(world.id)}&dimension=${encodeURIComponent(dim)}&at=${Math.round(camera.x)},${Math.round(ground + 28)},${Math.round(camera.z + 24)},180,35`;
  };
}
/** Switch between the flat map and the land in three dimensions. */
function setView3d(on: boolean): void {
  if (on && !relief) {
    try {
      relief = new Relief($<HTMLCanvasElement>("relief"));
    } catch (e) {
      notice.replaceChildren(el("h2", { textContent: "The 3D view can't be drawn here" }), el("p", { textContent: e instanceof Error ? e.message : String(e) }));
      notice.hidden = false;
      on = false;
    }
    if (relief) {
      if (paletteData) relief.setPalette(paletteData);
      relief.setBiomes(biomes);
      colourRelief();
      // start from about what the flat map showed
      orbit.distance = Math.min(700, Math.max(40, size.h / camera.scale / 0.73));
    }
  }
  view3d = on;
  flying = false;
  if (!on && document.pointerLockElement === mapEl) document.exitPointerLock();
  if (on) flyHint();
  if (on && matchMedia("(pointer: fine)").matches) steer();
  document.body.classList.toggle("relief", on);
  $("relief").hidden = !on;
  $("terrain").hidden = on;
  $("relief-mode").hidden = !on || !surface;
  for (const r of document.querySelectorAll<HTMLInputElement>('input[name="view"]')) r.checked = (r.value === "relief") === on;
  if (on) {
    hover = null;
    closeCard();
  }
  renderFollow();
  invalidate();
}
for (const r of document.querySelectorAll<HTMLInputElement>('input[name="view"]')) r.onchange = () => setView3d(r.value === "relief");
for (const r of document.querySelectorAll<HTMLInputElement>('input[name="relief"]')) {
  r.onchange = () => {
    if (relief) relief.mode = r.value as ReliefMode;
    invalidate();
  };
}
/** Turn, tilt, move and zoom the land with the pointer: `dx`, `dy` in pixels. */
function turnRelief(dx: number, dy: number, moving: boolean, mouse = false): void {
  if (moving) {
    const [mx, mz] = pan(orbit, size, dx, dy);
    setCamera({ ...camera, x: camera.x + mx, z: camera.z + mz });
  } else if (mouse && !following()) {
    // a mouse looks around as it does in the game, held or captured: the view goes where the mouse goes
    lookRelief(dx * 1.6, dy * 1.6);
  } else {
    // A finger takes hold of the land and turns it; a mouse turns the view, the other way round.
    // Around someone followed both swing the eye around them.
    const turn = (mouse ? dx : -dx) * 0.006;
    if (following()) followTurn += turn;
    orbit = { ...orbit, yaw: orbit.yaw + turn, pitch: Math.min(1.5, Math.max(0.12, orbit.pitch + dy * 0.005)) };
    invalidate();
  }
}
/** The eye starts to fly. From far above the land the game's pace looks like standing still, so
 * the speed starts in a gear that suits the distance; from there on it is the wheel's. */
function takeOff(): void {
  if (flying) return;
  flying = true;
  keys.gear = Math.min(8, Math.max(1, Math.round(orbit.distance / 60)));
}
/** Look around from where the eye is, as a captured mouse does: the eye stays, the point looked at swings. */
function lookRelief(dx: number, dy: number): void {
  if (following()) setFollow(false);
  takeOff();
  const [ex, ey, ez] = eye(orbit);
  const from = [camera.x + ex, lookY + ey, camera.z + ez] as const;
  // looked at from close by: the land that is loaded is the land around the point looked at
  orbit = { yaw: orbit.yaw + dx * 0.0025, pitch: Math.min(1.5, Math.max(-1.5, orbit.pitch + dy * 0.0025)), distance: Math.min(orbit.distance, 72) };
  const [nx, ny, nz] = eye(orbit);
  lookY = from[1] - ny;
  setCamera({ ...camera, x: from[0] - nx, z: from[2] - nz });
}
/** The held keys move the camera: over the flat map, or flying as a spectator does in the game. */
function keyStep(t: number): void {
  const dt = keyed ? Math.min((t - keyed) / 1000, 0.1) : 1 / 60;
  keyed = t;
  const a = keys.axes(true);
  if (!view3d) {
    if (!a.ahead && !a.side) return;
    const [dx, , dz] = flown({ ...a, rise: 0 }, 0, (keys.speed(1) * 900) / camera.scale, dt);
    return setCamera({ ...camera, x: camera.x + dx, z: camera.z + dz });
  }
  if (following()) setFollow(false);
  takeOff();
  const [dx, dy, dz] = flown(a, orbit.yaw, keys.speed(FLY_SPEED), dt);
  lookY += dy;
  setCamera({ ...camera, x: camera.x + dx, z: camera.z + dz });
}
/** Say the flying speed for a moment after the wheel changed it. */
let speedShown = 0;
function flySpeed(): void {
  const says = $("fly-speed");
  says.textContent = `Speed ${keys.gear >= 10 ? Math.round(keys.gear) : keys.gear.toFixed(1)}×`;
  says.hidden = false;
  clearTimeout(speedShown);
  speedShown = window.setTimeout(() => (says.hidden = true), 1200);
}
/** The keys, said once to someone with a keyboard; it goes away when they fly or after a while. */
let hinted = false;
function flyHint(): void {
  const hint = $("fly-hint");
  let seen = false;
  try {
    seen = localStorage.getItem("spectators.flyhint") === "seen";
  } catch {
    // a browser that keeps nothing: said once a visit
  }
  if (hinted || seen || embedded || !matchMedia("(pointer: fine)").matches) return;
  hinted = true;
  hint.hidden = false;
  window.setTimeout(() => (hint.hidden = true), 12_000);
}
function flyHintSeen(): void {
  if ($("fly-hint").hidden) return;
  $("fly-hint").hidden = true;
  try {
    localStorage.setItem("spectators.flyhint", "seen");
  } catch {
    // nothing kept
  }
}
function zoomRelief(factor: number): void {
  orbit = { ...orbit, distance: Math.min(900, Math.max(24, orbit.distance / factor)) };
  invalidate();
}

function resize(): void {
  size = { w: mapEl.clientWidth, h: mapEl.clientHeight };
  invalidate();
}

let hashTimer = 0;
function setCamera(next: Camera, opts: { keepFollow?: boolean } = {}): void {
  camera = { x: next.x, z: next.z, scale: clampScale(next.scale) };
  if (!opts.keepFollow && follow) setFollow(false);
  if (!card.hidden && cardAt) place(card, ...toScreen(camera, size, ...cardAt));
  invalidate();
  clearTimeout(hashTimer);
  hashTimer = window.setTimeout(() => {
    history.replaceState(null, "", formatHash(dim, camera));
    refreshNear();
  }, 250);
}
function flyTo(x: number, z: number, minScale = 2): void {
  setCamera({ x, z, scale: Math.max(camera.scale, minScale) });
}
function fit(): void {
  const box = tiles.extent();
  if (!box) return;
  const scale = Math.min(4, Math.min(size.w / (box[2] - box[0]), size.h / (box[3] - box[1])) * 0.9);
  setCamera({ x: (box[0] + box[2]) / 2, z: (box[1] + box[3]) / 2, scale });
}

/** The column for finding things: beside the map on a wide screen, a sheet at the bottom of a
 * narrow one, where shut means only its handle and the search field show. */
const narrow = matchMedia("(max-width: 720px)");
function setSide(open: boolean): void {
  document.body.classList.toggle("side-closed", !open);
  $("grip").setAttribute("aria-expanded", String(open));
  $("unfold").hidden = open || embedded;
}

// ---------------------------------------------------------------- data

async function openDimension(next: string, view?: Camera): Promise<void> {
  if (!world) return;
  dim = next;
  const d = world.dimensions.find((x) => x.id === dim);
  renderer.heights = [d?.min_y ?? -64, d?.height ?? 384];
  $<HTMLSelectElement>("dimension").value = dim;
  structures = [];
  markers = [];
  grid = null;
  selected = null;
  closeCard();
  fitted = !!view;
  if (view) camera = view;
  await tiles.open(world.id, dim).catch((e: unknown) => console.warn(String(e)));
  if (!fitted) {
    fitted = true;
    if (subject?.live && subject.world === world.id && subject.dimension === dim) setCamera({ x: subject.x, z: subject.z, scale: 2 }, { keepFollow: true });
    else fit();
  }
  history.replaceState(null, "", formatHash(dim, camera));
  showEmpty();
  await Promise.all([loadStructures(), loadMarkers()]);
  refreshNear();
}

function showEmpty(): void {
  if (tiles.count > 0 || !world) {
    notice.hidden = true;
    return;
  }
  notice.replaceChildren(
    el("h2", { textContent: "Nothing mapped here yet" }),
    el("p", { textContent: "The map fills in as the player you're watching loads chunks. Everything they see is kept, so it stays here after they leave." }),
  );
  notice.hidden = false;
}

async function loadStructures(): Promise<void> {
  if (!world) return;
  const [w, d] = [world.id, dim];
  const list = await api.structures(w, d, [camera.x, camera.z]).catch(() => [] as Structure[]);
  if (world?.id !== w || dim !== d) return;
  structures = list;
  renderPanel();
  invalidate();
}
async function loadContainers(): Promise<void> {
  if (!world) return;
  const w = world.id;
  const [list, pockets] = await Promise.all([api.containers(w).catch(() => stored), api.carried(w).catch(() => carried)]);
  if (world?.id !== w) return;
  [stored, carried] = [list, pockets];
  // the same container, as it is now
  if (selected?.type === "container") {
    const was = selected.item;
    const now = stored.find((c) => c.dimension === was.dimension && c.x === was.x && c.y === was.y && c.z === was.z && c.owner === was.owner);
    selected = now ? { type: "container", item: now } : null;
    if (now) select(selected);
    else closeCard();
  }
  renderPanel();
  invalidate();
}
async function loadMarkers(): Promise<void> {
  if (!world) return;
  const [w, d] = [world.id, dim];
  const list = await api.markers(w, d).catch(() => [] as Marker[]);
  if (world?.id !== w || dim !== d) return;
  markers = list;
  renderPanel();
  invalidate();
}

/** Things that depend on where the view is: the placement grid on screen and the explore list. */
let nearToken = 0;
async function refreshNear(): Promise<void> {
  if (!world) return;
  if (tab === "found" || tab === "pins") renderPanel();
  if (!exploreSet) {
    if (grid) {
      grid = null;
      invalidate();
    }
    return;
  }
  const token = ++nearToken;
  const [x0, z0, x1, z1] = bounds(camera, size).map((v) => Math.floor(v / 16)) as [number, number, number, number];
  const [w, d] = [world.id, dim];
  const cellsOnScreen = ((x1 - x0) / exploreSpacing + 1) * ((z1 - z0) / exploreSpacing + 1);
  const [onScreen, near] = await Promise.all([cellsOnScreen <= 600 ? api.grid(w, d, exploreSet, [x0, z0, x1, z1]).catch(() => null) : Promise.resolve(null), api.explore(w, d, exploreSet, [camera.x, camera.z]).catch(() => null)]);
  if (token !== nearToken) return;
  grid = onScreen;
  if (near) {
    exploreList = near.cells;
    exploreSpacing = near.spacing;
  }
  if (tab === "explore") renderPanel();
  invalidate();
}

// ---------------------------------------------------------------- the list beside the map

const distance = (x: number, z: number): number => Math.hypot(x - camera.x, z - camera.z);
const seal = (kind: string): HTMLElement => {
  const s = el("span", { className: "seal" });
  s.style.color = sealColour(kind);
  s.innerHTML = `<svg viewBox="0 0 16 16" aria-hidden="true"><path d="${glyphPath(kind)}"/></svg>`;
  return s;
};
const far = (x: number, z: number): HTMLElement => el("span", { className: "far", textContent: `${fmt(distance(x, z))} m` });

/** The project's subject, on the map: by the name the site gives it. */
function showSubject(name: string): void {
  const s = subjects.find((p) => p.name.toLowerCase() === name.toLowerCase() && p.world === world?.id);
  if (s) visit({ type: "subject", item: s });
}
/** Take in what the site reports: the line above the tabs, the tab itself, and the boxes on the map. */
function showStatus(next: Status | null): void {
  status = next && typeof next === "object" ? next : null;
  const headline = $<HTMLButtonElement>("headline");
  const s = share(status?.progress);
  $("tab-project").hidden = !status && !activity?.subjects?.length;
  $("opt-project-row").hidden = !status?.areas?.length;
  headline.hidden = !status || s === null || embedded;
  if (status && s !== null) {
    const bar = el("span", { className: "bar" });
    bar.style.setProperty("--share", `${(s * 100).toFixed(2)}%`);
    headline.replaceChildren(el("span", { className: "what", textContent: status.title ?? "Project" }), el("span", { className: "numeric", textContent: percent(s) }), bar);
  }
  // the target surface is large and seldom changes: fetched when the status names a new version
  const version = status?.surface?.version ?? "";
  if (version !== surfaceVersion) {
    surfaceVersion = version;
    if (!version) surface = null;
    else void api.surface().then((s) => {
      if (surfaceVersion !== version || !Array.isArray(s?.rows)) return;
      surface = s;
      realView();
      regionKey = "";
      designImage = null;
      const pixels = designPixels(s);
      if (pixels) {
        designImage = document.createElement("canvas");
        [designImage.width, designImage.height] = [pixels.width, pixels.height];
        designImage.getContext("2d")!.putImageData(new ImageData(pixels.data, pixels.width, pixels.height), 0, 0);
      }
      $("opt-design-row").hidden = !designImage;
      $("relief-mode").hidden = !view3d;
      invalidate();
    }, () => {
      // asked for again with the next status
      if (surfaceVersion === version) surfaceVersion = "";
    });
  }
  $("relief-mode").hidden = !view3d || !surface;
  realView();
  if (tab === "project") renderPanel();
  invalidate();
}
$("headline").onclick = () => $("tab-project").click();

function renderPanel(): void {
  const panel = $("panel");
  const q = query.trim().toLowerCase();
  holding = q.length < 2 ? null : new Map(stored.flatMap((c) => (has(within(c), q).n ? [[c, has(within(c), q).n] as const] : [])));
  if (holding && !holding.size) holding = null;
  const coords = /^(-?\d+)[\s,]+(?:(-?\d+)[\s,]+)?(-?\d+)$/.exec(query.trim());
  const out: Node[] = [];

  if (coords) {
    const [x, z] = [Number(coords[1]), Number(coords[3])];
    out.push(el("ul", { className: "places" }, [el("li", {}, [row(el("span", { className: "flag" }), `Go to ${fmt(x)}, ${fmt(z)}`, "", far(x, z), () => flyTo(x, z))])]));
  } else if (tab === "found" || (q && tab !== "explore")) {
    const counts = new Map<string, number>();
    for (const s of structures) counts.set(s.kind, (counts.get(s.kind) ?? 0) + 1);
    const people = peopleRows(q);
    if (people.length) out.push(el("h2", { textContent: "Players" }), el("ul", { className: "places" }, people));
    const things = q.length < 2 ? [] : itemRows(q);
    if (things.length) out.push(el("h2", { textContent: "Items" }), el("ul", { className: "places" }, things));
    const animals = q.length < 2 ? [] : herdRows(q);
    if (animals.length) out.push(el("h2", { textContent: "Animals, where last seen" }), el("ul", { className: "places" }, animals));
    if (tab === "found" && !q) {
      if (!structures.length) out.push(el("p", { textContent: "No structures found in the stored chunks yet. They're recognised from what's in a chunk: bells, bookshelves, spawners, portal frames and more." }));
      else {
        out.push(
          el("h2", { textContent: "Places" }),
          el(
            "div",
            { className: "kinds" },
            // the most common first, and always in the same order
            [...counts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([kind, n]) => {
              const b = el("button", { className: "tag", title: `Show or hide ${label(kind)} on the map` }, [seal(kind), named(kind), el("span", { className: "n", textContent: String(n) })]);
              b.setAttribute("aria-pressed", String(!hiddenKinds.has(kind)));
              b.onclick = () => {
                if (!hiddenKinds.delete(kind)) hiddenKinds.add(kind);
                renderPanel();
                invalidate();
              };
              return b;
            }),
          ),
        );
      }
    }
    const pins = q ? markers.filter((m) => m.label.toLowerCase().includes(q) || m.note.toLowerCase().includes(q)) : [];
    const found = structures.filter((s) => !hiddenKinds.has(s.kind) && (!q || label(s.kind).includes(q) || s.detail.includes(q))).sort((a, b) => distance(a.x, a.z) - distance(b.x, b.z));
    const items = [...pins.map(markerRow), ...found.slice(0, 80).map(structureRow)];
    if (items.length) out.push(...(q ? [el("h2", { textContent: "Places" })] : []), el("ul", { className: "places" }, items));
    else if (q && !people.length && !things.length && !animals.length) out.push(el("p", { textContent: `Nothing called "${query.trim()}" yet. Try a kind of place, like village or spawner, an item like iron, or coordinates like 120 -340.` }));
  } else if (tab === "project") {
    out.push(...projectPanel(status, Date.now() / 1000, showSubject, activity?.subjects ?? []));
  } else if (tab === "pins") {
    if (!markers.length) out.push(el("p", { textContent: info?.can_edit === false ? "No pins yet." : "No pins yet. Right-click the map (or press and hold) where you want one." }));
    else out.push(el("ul", { className: "places" }, [...markers].sort((a, b) => distance(a.x, a.z) - distance(b.x, b.z)).map(markerRow)));
  } else {
    out.push(...explorePanel());
  }
  panel.replaceChildren(...out);
}

function row(icon: HTMLElement, name: string, sub: string, right: HTMLElement, go: () => void, current = false): HTMLElement {
  const b = el("button", {}, [icon, el("span", { className: "name" }, sub ? [name + " ", el("small", { textContent: sub })] : [name]), right]);
  if (current) b.setAttribute("aria-current", "true");
  b.onclick = go;
  return b;
}
function structureRow(s: Structure): HTMLElement {
  const current = selected?.type === "structure" && selected.item === s;
  return el("li", {}, [row(seal(s.kind), named(s.kind), s.detail ? label(s.detail) : "", far(s.x, s.z), () => select({ type: "structure", item: s }, true), current)]);
}
function markerRow(m: Marker): HTMLElement {
  const flag = el("span", { className: "flag" });
  flag.style.background = m.color;
  return el("li", {}, [row(flag, m.label, m.note, far(m.x, m.z), () => select({ type: "marker", item: m }, true), selected?.type === "marker" && selected.item.id === m.id)]);
}

/** Someone in the list: their head if heads are on, or the mark they have on the map. */
const who = (kind: string, away: boolean, uuid?: string | null): HTMLElement => {
  const url = headUrl(uuid);
  const mark = el("span", { className: `who ${kind}${away ? " away" : ""}` });
  if (!url) return mark;
  const face = el("img", { className: `who face${away ? " away" : ""}`, src: url, alt: "", width: 24, height: 24 });
  face.onerror = () => face.replaceWith(mark);
  return face;
};
const elsewhere = (d: string): HTMLElement => el("span", { className: "far", textContent: named((world?.dimensions.find((x) => x.id === d)?.name ?? d).replace(/^minecraft:/, "").replace(/^the_/, "")) });
const where = (p: { x: number; z: number; dimension: string }): HTMLElement => (p.dimension === dim ? far(p.x, p.z) : elsewhere(p.dimension));
/** Go to something that may be in another dimension. */
function visit(hit: Hit & { item: { x: number; z: number; dimension: string } }): void {
  const { x, z, dimension } = hit.item;
  if (dimension === dim) return select(hit, true);
  // like any other move of the view, this ends following: it would pull the view straight back
  if (follow) setFollow(false);
  void openDimension(dimension, { x, z, scale: Math.max(camera.scale, 2) }).then(() => select(hit));
}

/** How many of what's asked for is among these items, and which of them: "iron" finds ingots, ore and tools alike. */
function has(items: [string, number][], q: string): { n: number; names: string[] } {
  const hits = items.filter(([name]) => label(name).includes(q));
  return { n: hits.reduce((n, [, count]) => n + count, 0), names: [...new Set(hits.map(([name]) => label(name)))] };
}
/** Everything in a container, with what is packed inside the shulker boxes and bundles in it. */
const within = (c: Stored): [string, number][] => [...c.items, ...(c.packed ?? [])];
const several = (names: string[]): string => (names.length > 2 ? `${names.slice(0, 2).join(", ")} and ${names.length - 2} more` : names.join(" and "));
const boxName = (c: Stored): string => (c.owner ? `${c.by}'s ender chest` : (c.title ?? label(c.block)));
/** Where an item is: on the players being watched, then in the containers they have looked into, the most first. */
/** Where animals of a kind were last seen, the most recent first: asked for when someone searches. */
let herds: Herd[] = [];
let herdsAt = 0;
function herdRows(q: string): HTMLElement[] {
  if (!world) return [];
  // the list is small and changes slowly: fetched again when a search finds it a minute old
  if (Date.now() - herdsAt > 60_000) {
    herdsAt = Date.now();
    const w = world.id;
    void api.herds(w).then((list) => {
      if (world?.id !== w) return;
      herds = list;
      if (query.trim().length >= 2 && tab !== "explore") renderPanel();
    }, () => {});
  }
  const now = Date.now() / 1000;
  return herds
    .filter((h) => label(h.kind).includes(q))
    .slice(0, 40)
    .map((h) => {
      const [x, y, z] = h.at;
      const mark = el("img", { className: "who face", alt: "", width: 20, height: 20 });
      const url = headUrl(mobSkin(h.kind));
      if (url) mark.src = url;
      const sign = url ? mark : el("span", { className: "who creature" });
      const seen = now - h.seen < 90 ? "there now" : `seen ${age(now - h.seen)}`;
      const go = (): void => {
        if (h.dimension !== dim) return void openDimension(h.dimension, { x, z, scale: Math.max(camera.scale, 3) });
        flyTo(x, z, 3);
      };
      return el("li", {}, [row(sign, `${fmt(h.count)} ${label(h.kind)}`, `${seen}, at ${fmt(x)}, ${fmt(y)}, ${fmt(z)}`, where({ x, z, dimension: h.dimension }), go)]);
    });
}
function itemRows(q: string): HTMLElement[] {
  if (!world) return [];
  const rows: [number, HTMLElement][] = [];
  for (const k of carried) {
    const s = subjects.find((s) => s.world === world!.id && s.name === k.name);
    const { n, names } = has(k.items, q);
    if (!s || !n) continue;
    const hit: Hit = { type: "subject", item: s };
    rows.push([Infinity, el("li", {}, [row(who("subject", !s.live, s.uuid), `${fmt(n)} ${several(names)}`, `carried by ${s.name}`, where(s), () => visit(hit))])]);
  }
  for (const [c, n] of holding ?? []) {
    const hit: Hit = { type: "container", item: c };
    const sub = `${boxName(c)}, seen ${age(Date.now() / 1000 - c.seen)}`;
    rows.push([n, el("li", {}, [row(el("span", { className: "crate" }), `${fmt(n)} ${several(has(within(c), q).names)}`, sub, where(c), () => visit(hit), selected?.type === "container" && selected.item === c)])]);
  }
  return rows.sort((a, b) => b[0] - a[0]).slice(0, 40).map(([, li]) => li);
}
/** What's in something, the most first. */
function itemList(items: [string, number][]): HTMLElement {
  const lines = items.slice(0, 30).map(([name, n]) => el("li", {}, [el("span", { className: "num", textContent: fmt(n) }), ` ${label(name)}`]));
  if (items.length > 30) lines.push(el("li", { className: "more", textContent: `and ${items.length - 30} more kinds` }));
  return el("ul", { className: "items" }, lines);
}

/** Everyone known in this world: the players being watched, then whoever they see or last saw. */
function peopleRows(q: string): HTMLElement[] {
  if (!world) return [];
  const rows: HTMLElement[] = [];
  for (const s of subjects) {
    if (s.world !== world.id || (q && !s.name.toLowerCase().includes(q))) continue;
    const hit: Hit = { type: "subject", item: s };
    rows.push(el("li", {}, [row(who("subject", !s.live, s.uuid), s.name, s.live ? "playing now" : "last seen here", where(s), () => visit(hit), selected?.type === "subject" && selected.item.name === s.name)]));
  }
  for (const p of showPlayers ? entities.players(world.id, performance.now()) : []) {
    if (q && !(p.name ?? "").toLowerCase().includes(q)) continue;
    const hit: Hit = { type: "entity", item: p };
    const sub = p.left === null ? `with ${p.by}` : `seen ${age(Date.now() / 1000 - p.left)}`;
    rows.push(el("li", {}, [row(who("player", p.left !== null, p.uuid), p.name ?? "player", sub, where(p), () => visit(hit), selected?.type === "entity" && selected.item === p)]));
  }
  return rows;
}

function explorePanel(): Node[] {
  const sets = (info?.sets ?? []).filter((s) => dimName().endsWith(s.dimension));
  const choose = el("select", { className: "field", ariaLabel: "Kind of structure" }, [el("option", { value: "", textContent: "Choose a structure" }), ...sets.map((s) => el("option", { value: s.name, textContent: named(s.name), selected: s.name === exploreSet }))]);
  choose.onchange = () => {
    exploreSet = choose.value;
    exploreList = [];
    exploreSpacing = sets.find((s) => s.name === exploreSet)?.spacing ?? 34;
    renderPanel();
    void refreshNear();
  };
  const out: Node[] = [el("div", { className: "controls" }, [choose])];
  const set = sets.find((s) => s.name === exploreSet);
  if (!set) {
    out.push(el("p", { textContent: "Most structures generate on a grid: at most one per cell, somewhere in a fixed part of it. Pick one to see which cells have been looked at and where it still pays to go." }));
    return out;
  }
  const span = set.spacing - set.separation;
  out.push(
    el("p", {
      textContent: `One candidate per ${set.spacing}×${set.spacing} chunks, inside the first ${span}×${span}. ${world?.seed_known ? "The seed is known, so each cell's exact spot is marked with a cross." : "Without the world seed, a cell counts as searched once that whole part has been seen."}`,
    }),
  );
  const open = exploreList.filter((c) => !c.found && c.candidate_known !== true && c.known < c.total);
  if (!exploreList.length) out.push(el("p", { textContent: "Looking…" }));
  else if (!open.length) out.push(el("p", { textContent: "Every cell near here has been searched." }));
  else {
    out.push(
      el(
        "ul",
        { className: "places" },
        open.slice(0, 40).map((c) => {
          const [x, z] = c.candidate ? [c.candidate[0] * 16 + 8, c.candidate[1] * 16 + 8] : [(c.cx * set.spacing + span / 2) * 16, (c.cz * set.spacing + span / 2) * 16];
          const meter = el("span", { className: "meter", title: `${Math.round((c.known / c.total) * 100)}% seen` });
          meter.style.setProperty("--share", `${(c.known / c.total) * 100}%`);
          const what = c.candidate ? "exact spot, not seen" : `${Math.round((c.known / c.total) * 100)}% seen`;
          return el("li", {}, [row(meter, `${fmt(x)}, ${fmt(z)}`, what, far(x, z), () => flyTo(x, z, 0.5))]);
        }),
      ),
    );
  }
  return out;
}

const dimName = (): string => world?.dimensions.find((d) => d.id === dim)?.name ?? dim;

// ---------------------------------------------------------------- selection card and context menu

const card = $<HTMLDivElement>("card");
/** The block the card is about: when the view moves under an open card, the card goes with it. */
let cardAt: [number, number] | null = null;
function closeCard(): void {
  card.hidden = true;
}
function place(node: HTMLElement, px: number, py: number): void {
  node.hidden = false;
  const r = node.getBoundingClientRect();
  node.style.left = `${Math.max(8, Math.min(size.w - r.width - 8, px + 14))}px`;
  node.style.top = `${Math.max(8, Math.min(size.h - r.height - 8, py + 14))}px`;
}
const copy = (text: string, button: HTMLButtonElement): void => {
  void navigator.clipboard?.writeText(text).then(() => {
    const was = button.textContent;
    button.textContent = "Copied";
    setTimeout(() => (button.textContent = was), 1200);
  });
};
const act = (text: string, run: (b: HTMLButtonElement) => void): HTMLButtonElement => {
  const b = el("button", { className: "button plain compact", textContent: text });
  b.onclick = () => run(b);
  return b;
};

function select(hit: Hit | null, fly = false): void {
  selected = hit;
  invalidate();
  if (!hit) return closeCard();
  // on a narrow screen the list would cover what was picked
  if (narrow.matches) setSide(false);
  const { x, z } = hit.type === "cell" ? { x: (hit.item.candidate?.[0] ?? 0) * 16 + 8, z: (hit.item.candidate?.[1] ?? 0) * 16 + 8 } : hit.item;
  if (fly) flyTo(x, z);
  const y = hit.type === "cell" ? null : hit.item.y;
  const where = `${fmt(x)}, ${y === null ? "" : `${fmt(y)}, `}${fmt(z)}`;
  const body: Node[] = [];
  if (hit.type === "structure") {
    const s = hit.item;
    body.push(el("h3", { textContent: named(s.kind) }));
    const facts = [s.detail && label(s.detail), s.chunks > 1 && `across ${s.chunks} chunks`].filter(Boolean).join(", ");
    if (facts) body.push(el("p", { textContent: facts }));
  } else if (hit.type === "marker") {
    body.push(el("h3", { textContent: hit.item.label }));
    if (hit.item.note) body.push(el("p", { textContent: hit.item.note }));
  } else if (hit.type === "subject") {
    const s = hit.item;
    const act = s.live ? doingOf(s.name) : undefined;
    body.push(el("h3", { textContent: s.name }), act ? el("p", {}, [chip(act)]) : el("p", { textContent: s.live ? "Playing now" : "Last seen here" }));
    if (act) body.push(...doingDetails(act));
    if (s.live && info?.join) body.push(el("p", {}, ["To watch in Minecraft, join ", el("code", { textContent: info.join }), ` and take ${s.name}'s portal.`]));
    const pockets = carried.find((k) => k.world === s.world && k.name === s.name);
    if (s.live && pockets?.items.length) body.push(el("h4", { textContent: "Carrying" }), itemList(pockets.items));
    const ender = stored.find((c) => c.owner && c.by === s.name);
    if (ender) body.push(el("h4", { textContent: `Ender chest, seen ${age(Date.now() / 1000 - ender.seen)}` }), itemList(ender.items));
    if (ender?.packed?.length) body.push(el("h4", { textContent: "Packed inside its boxes" }), itemList(ender.packed));
  } else if (hit.type === "container") {
    const c = hit.item;
    body.push(el("h3", { textContent: sentence(boxName(c)) }));
    body.push(el("p", { textContent: `Seen ${age(Date.now() / 1000 - c.seen)} by ${c.by}. ${c.used ? `${c.used} of ${c.slots} slots in use.` : "It was empty."}` }));
    if (c.items.length) body.push(itemList(c.items));
    if (c.packed?.length) body.push(el("h4", { textContent: "Packed inside its boxes" }), itemList(c.packed));
  } else if (hit.type === "entity") {
    const e = hit.item;
    const what = e.class === "player" ? "Player" : e.name ? label(e.kind) : "";
    const seen = e.left === null ? `seen by ${e.by}` : `last seen ${age(Date.now() / 1000 - e.left)} by ${e.by}`;
    const line = what ? `${what}, ${seen}` : seen;
    body.push(el("h3", { textContent: e.name ?? named(e.kind) }), el("p", { textContent: sentence(line) }));
    if (hit.n) body.push(el("p", { textContent: `One of ${fmt(hit.n)} together here. Zoom in to tell them apart.` }));
    const under = below(e);
    if (under) body.push(el("p", { textContent: `${fmt(under)} ${under === 1 ? "block" : "blocks"} below the surface.` }));
  } else {
    body.push(el("h3", { textContent: `${named(exploreSet)} spot` }), el("p", { textContent: hit.item.found ? "Found." : hit.item.candidate_known ? "This chunk has been seen. If nothing is marked here, the biome didn't allow one." : "Nobody has seen this chunk yet." }));
  }
  body.push(el("p", { className: "num", textContent: where }));
  const acts = el("div", { className: "acts" }, [act("Copy coordinates", (b) => copy(`${Math.round(x)} ${y === null ? "~" : Math.round(y)} ${Math.round(z)}`, b))]);
  if (hit.type === "marker") acts.append(act("Edit pin", () => editPin(hit.item)));
  else if (hit.type === "subject") {
    if (hit.item.live && !embedded)
      acts.append(
        act("Follow", () => {
          subject = hit.item;
          setFollow(true);
          closeCard();
        }),
      );
    // the site's own 3D viewer, if it has one: the world from this subject's eyes
    if (info?.viewer && !embedded) acts.append(el("a", { className: "button plain compact", href: `view/#${encodeURIComponent(hit.item.name)}`, textContent: "Watch in 3D" }));
  } else if (hit.type !== "entity") acts.append(act("Pin this", () => editPin({ x: Math.round(x), y, z: Math.round(z), label: hit.type === "structure" ? label(hit.item.kind) : hit.type === "container" ? boxName(hit.item) : label(exploreSet), color: BANNERS[0]!, note: "" })));
  body.push(acts);
  card.replaceChildren(...body);
  cardAt = [x, z];
  place(card, ...toScreen(camera, size, x, z));
  if (tab !== "explore") renderPanel();
}

const menu = $<HTMLMenuElement>("context");
function openMenu(px: number, py: number): void {
  const [x, z] = toWorld(camera, size, px, py).map(Math.floor) as [number, number];
  const y = readAt(x, z)?.height ?? null;
  const item = (text: string, run: (b: HTMLButtonElement) => void, keep = false): HTMLElement => {
    const b = el("button", { textContent: text });
    b.onclick = () => {
      run(b);
      if (!keep) menu.hidden = true;
    };
    return el("li", {}, [b]);
  };
  menu.replaceChildren(
    item("Add a pin here", () => editPin({ x, y, z, label: "", color: BANNERS[0]!, note: "" })),
    item(`Copy ${x} ${y ?? "~"} ${z}`, (b) => copy(`${x} ${y ?? "~"} ${z}`, b), true),
    item("Copy a link to this spot", (b) => copy(`${location.origin}${location.pathname}?world=${encodeURIComponent(world?.id ?? "")}&pin=${x},${z}${formatHash(dim, { x, z, scale: camera.scale })}`, b), true),
  );
  place(menu, px - 10, py - 10);
}

// ---------------------------------------------------------------- pins

const dialog = $<HTMLDialogElement>("pin-dialog");
let editing: Marker | Omit<Marker, "id"> | null = null;
const colours = $("pin-colours");
for (const c of BANNERS) {
  const input = el("input", { type: "radio", name: "pin-colour", value: c });
  const swatch = el("span");
  swatch.style.background = c;
  colours.append(el("label", { title: c }, [input, swatch]));
}
function editPin(m: Marker | Omit<Marker, "id">): void {
  editing = m;
  closeCard();
  const existing = "id" in m;
  $("pin-title").textContent = existing ? "Edit pin" : "New pin";
  $<HTMLInputElement>("pin-label").value = m.label;
  $<HTMLInputElement>("pin-x").value = String(m.x);
  $<HTMLInputElement>("pin-y").value = m.y === null ? "" : String(m.y);
  $<HTMLInputElement>("pin-z").value = String(m.z);
  $<HTMLTextAreaElement>("pin-note").value = m.note;
  for (const r of colours.querySelectorAll<HTMLInputElement>("input")) r.checked = r.value === (BANNERS.includes(m.color) ? m.color : BANNERS[0]);
  $("pin-delete").hidden = !existing;
  $("pin-token-row").hidden = info?.can_edit !== false;
  $("pin-error").textContent = info?.can_edit === false ? "This map is read-only from here. Enter its edit token to add pins." : "";
  dialog.showModal();
  $<HTMLInputElement>("pin-label").focus();
}
async function savePin(remove: boolean): Promise<void> {
  if (!editing || !world) return;
  const token = $<HTMLInputElement>("pin-token").value.trim();
  if (token) {
    api.setToken(token);
    remember("spectators.token", token);
  }
  const y = $<HTMLInputElement>("pin-y").value;
  const next = {
    ...editing,
    label: $<HTMLInputElement>("pin-label").value.trim(),
    x: Math.round(Number($<HTMLInputElement>("pin-x").value)),
    y: y === "" ? null : Math.round(Number(y)),
    z: Math.round(Number($<HTMLInputElement>("pin-z").value)),
    note: $<HTMLTextAreaElement>("pin-note").value.trim(),
    color: colours.querySelector<HTMLInputElement>("input:checked")?.value ?? BANNERS[0]!,
  };
  try {
    if (remove && "id" in next) await api.deleteMarker(next.id);
    else if ("id" in next) await api.saveMarker(next);
    else await api.addMarker(world.id, dim, next);
    dialog.close();
    selected = null;
    await loadMarkers();
  } catch (e) {
    const message = e instanceof Error ? e.message : String(e);
    $("pin-token-row").hidden = !/^40[13]/.test(message);
    $("pin-error").textContent = /^40[13]/.test(message) ? "That needs this map's edit token." : `The pin wasn't saved: ${message}`;
  }
}
$<HTMLFormElement>("pin-form").onsubmit = (e) => {
  e.preventDefault();
  void savePin(false);
};
$("pin-delete").onclick = () => void savePin(true);
$("pin-cancel").onclick = () => dialog.close();

// ---------------------------------------------------------------- reading the map

function readAt(x: number, z: number): { block: string; height: number; depth: number; biome: string; light: number; seen: number } | null {
  const hit = tiles.at(x, z);
  if (!hit) return null;
  const { data } = hit.tile;
  const state = data.block[hit.index]!;
  if (state === UNKNOWN) return null;
  const name = blocks && stateBlock ? (blocks.names[stateBlock[state] ?? 0] ?? "") : "";
  return { block: name, height: data.height[hit.index]!, depth: data.depth[hit.index]!, biome: biomes[data.biome[hit.index]!]?.name ?? "", light: data.light[hit.index]!, seen: data.seen[hit.chunk]! };
}
function updateReadout(): void {
  if (!hover) return;
  const [x, z] = [Math.floor(hover[0]), Math.floor(hover[1])];
  const r = readAt(x, z);
  $("coords").textContent = r ? `${fmt(x)}, ${fmt(r.height)}, ${fmt(z)}` : `${fmt(x)}, ${fmt(z)}`;
  if (!r) {
    $("what").textContent = tiles.count ? "Not seen yet" : "";
    $("seen").textContent = "";
    return;
  }
  const ground = r.depth > 0 ? `water, ${r.depth >= 255 ? "very deep" : `${r.depth} deep`}${r.block && r.block !== "air" ? ` over ${label(r.block)}` : ""}` : label(r.block);
  const where = [ground, r.biome && label(r.biome.replace(/^minecraft:/, ""))].filter(Boolean).join(" in ");
  $("what").textContent = renderer.layer === "light" ? `${where}: ${describeLight(r.light)}` : where;
  $("seen").textContent = r.seen ? `seen ${age(Date.now() / 1000 - r.seen)}` : "";
}

// ---------------------------------------------------------------- input

const pointers = new Map<number, { x: number; y: number }>();
let drag: { x: number; y: number; moved: number; pinch: number } | null = null;
let hold = 0;
const local = (e: { clientX: number; clientY: number }): [number, number] => {
  const r = mapEl.getBoundingClientRect();
  return [e.clientX - r.left, e.clientY - r.top];
};

mapEl.addEventListener("pointerdown", (e) => {
  if (e.button === 2) return;
  // a mouse on the map means a keyboard beside it: the keys are the camera's from here on
  if (e.pointerType === "mouse") {
    e.preventDefault();
    steer();
  }
  mapEl.setPointerCapture(e.pointerId);
  const [x, y] = local(e);
  pointers.set(e.pointerId, { x, y });
  menu.hidden = true;
  if (pointers.size === 1) {
    drag = { x, y, moved: 0, pinch: 0 };
    clearTimeout(hold);
    if (e.pointerType === "touch") hold = window.setTimeout(() => drag && drag.moved < 6 && pointers.size === 1 && !view3d && openMenu(x, y), 550);
  } else if (pointers.size === 2 && drag) {
    const [a, b] = [...pointers.values()] as [{ x: number; y: number }, { x: number; y: number }];
    drag.pinch = Math.hypot(a.x - b.x, a.y - b.y);
  }
});
mapEl.addEventListener("pointermove", (e) => {
  const [x, y] = local(e);
  const p = pointers.get(e.pointerId);
  if (view3d && document.pointerLockElement === mapEl) {
    if (e.movementX || e.movementY) lookRelief(e.movementX, e.movementY);
    return;
  }
  if (p && drag && view3d) {
    const [dx, dy] = [x - p.x, y - p.y];
    drag.moved += Math.abs(dx) + Math.abs(dy);
    if (pointers.size === 1) {
      if (drag.moved > 3) turnRelief(dx, dy, e.shiftKey, e.pointerType === "mouse");
    } else if (pointers.size === 2) {
      // two fingers: each moves the land by half of what it travels, and their distance zooms
      const other = [...pointers.entries()].find(([id]) => id !== e.pointerId)![1];
      const [before, after] = [Math.hypot(p.x - other.x, p.y - other.y), Math.hypot(x - other.x, y - other.y)];
      turnRelief(dx / 2, dy / 2, true);
      if (before > 0 && after > 0) zoomRelief(after / before);
    }
    p.x = x;
    p.y = y;
    return;
  }
  if (view3d) return;
  if (p && drag) {
    if (pointers.size === 1) {
      drag.moved += Math.abs(x - p.x) + Math.abs(y - p.y);
      if (drag.moved > 3) {
        mapEl.classList.add("dragging");
        setCamera({ ...camera, x: camera.x - (x - p.x) / camera.scale, z: camera.z - (y - p.y) / camera.scale });
        closeCard();
      }
    }
    p.x = x;
    p.y = y;
    if (pointers.size === 2) {
      const [a, b] = [...pointers.values()] as [{ x: number; y: number }, { x: number; y: number }];
      const d = Math.hypot(a.x - b.x, a.y - b.y);
      if (drag.pinch > 0 && d > 0) setCamera(zoomAt(camera, size, (a.x + b.x) / 2, (a.y + b.y) / 2, d / drag.pinch));
      drag.pinch = d;
      drag.moved += 10;
    }
    return;
  }
  hover = toWorld(camera, size, x, y);
  mapEl.classList.toggle("pointing", !!overlay.pick(x, y));
  updateReadout();
  if (camera.scale >= 6) invalidate();
});
const release = (e: PointerEvent): void => {
  const [x, y] = local(e);
  pointers.delete(e.pointerId);
  clearTimeout(hold);
  if (pointers.size === 0 && drag) {
    if (drag.moved <= 3 && menu.hidden) {
      const hit = overlay.pick(x, y);
      // a click on the land itself takes the mouse, as the game does: move it to look around, Esc gives it back
      if (view3d && !hit && e.pointerType === "mouse" && e.type === "pointerup" && document.pointerLockElement !== mapEl) {
        void Promise.resolve(mapEl.requestPointerLock()).catch(() => {});
        flyHintSeen();
      } else if (document.pointerLockElement !== mapEl) select(hit);
    }
    drag = null;
    mapEl.classList.remove("dragging");
  }
};
mapEl.addEventListener("pointerup", release);
mapEl.addEventListener("pointercancel", release);
mapEl.addEventListener("pointerleave", () => {
  hover = null;
  invalidate();
});
mapEl.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    const [x, y] = local(e);
    const step = e.deltaMode === 1 ? e.deltaY * 32 : e.deltaY;
    // while flying the wheel is the speed, as in the game; otherwise it is the distance
    if (view3d && (document.pointerLockElement === mapEl || keys.moving)) {
      keys.wheel(step);
      return flySpeed();
    }
    if (view3d) return zoomRelief(Math.exp(-step * (e.ctrlKey ? 0.01 : 0.0018)));
    setCamera(zoomAt(camera, size, x, y, Math.exp(-step * (e.ctrlKey ? 0.01 : 0.0018))), { keepFollow: follow });
    closeCard();
  },
  { passive: false },
);
mapEl.addEventListener("dblclick", (e) => {
  if (view3d) return;
  const [x, y] = local(e);
  setCamera(zoomAt(camera, size, x, y, 2));
});
mapEl.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  if (embedded || view3d) return;
  const [x, y] = local(e);
  openMenu(x, y);
});
// The camera's keys work wherever the keyboard is, unless something is being typed: W A S D and
// the arrows move, + and - zoom, and in 3D Space and Shift rise and sink.
document.addEventListener("keydown", (e) => {
  if (typing(e.target) || dialog.open || e.altKey || e.metaKey) return;
  // with Ctrl held a key is the browser's (Ctrl+W closes the tab), unless the keyboard is ours in full screen
  if (e.ctrlKey && !keys.ctrlSafe) return;
  const zoom = e.key === "+" || e.key === "=" ? 1.5 : e.key === "-" ? 1 / 1.5 : 0;
  if (zoom) {
    e.preventDefault();
    return view3d ? zoomRelief(zoom) : setCamera(zoomAt(camera, size, size.w / 2, size.h / 2, zoom), { keepFollow: follow });
  }
  const rise = e.code === "Space" || e.code.startsWith("Shift");
  // Space presses the button it is on; on the flat map there is no up or down
  if (rise && (!view3d || (e.code === "Space" && (e.target as HTMLElement).closest?.("button, a, label, summary")))) return;
  if (keys.down(e.code, performance.now(), e.repeat)) {
    e.preventDefault();
    if (view3d) flyHintSeen();
    invalidate();
  }
});
document.addEventListener("keyup", (e) => keys.up(e.code));
window.addEventListener("blur", () => keys.clear());
// In full screen a page may keep the keyboard to itself (where the browser can): then Ctrl is the sprint key it is in the game.
document.addEventListener("fullscreenchange", () => {
  const board = (navigator as unknown as { keyboard?: { lock?(): Promise<void>; unlock?(): void } }).keyboard;
  if (document.fullscreenElement && board?.lock) void board.lock().then(() => (keys.ctrlSafe = true), () => {});
  else {
    keys.ctrlSafe = false;
    board?.unlock?.();
  }
});
mapEl.addEventListener("keydown", (e) => {
  const moves: Record<string, () => void> = {
    "0": fit,
    Escape: () => {
      select(null);
      menu.hidden = true;
    },
  };
  const move = moves[e.key];
  if (move) {
    e.preventDefault();
    move();
  }
});
document.addEventListener("pointerdown", (e) => {
  if (!menu.hidden && !menu.contains(e.target as Node)) menu.hidden = true;
});

$("zoom-in").onclick = () => (view3d ? zoomRelief(1.6) : setCamera(zoomAt(camera, size, size.w / 2, size.h / 2, 1.6), { keepFollow: follow }));
$("zoom-out").onclick = () => (view3d ? zoomRelief(1 / 1.6) : setCamera(zoomAt(camera, size, size.w / 2, size.h / 2, 1 / 1.6), { keepFollow: follow }));
$("zoom-fit").onclick = fit;
/** The layers stay open while the map is looked at, on a wide screen. On a narrow one they cover
 * it, so touching the map puts them away. */
function setLayers(open: boolean): void {
  $("layers").hidden = !open;
  $("layers-toggle").setAttribute("aria-expanded", String(open));
}
$("layers-toggle").onclick = () => setLayers($("layers").hasAttribute("hidden"));
mapEl.addEventListener("pointerdown", () => {
  if (narrow.matches) setLayers(false);
});
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !$("layers").hidden && !dialog.open) {
    setLayers(false);
    $("layers-toggle").focus();
  }
});

for (const r of document.querySelectorAll<HTMLInputElement>('input[name="layer"]')) {
  r.onchange = () => {
    renderer.layer = r.value as Layer;
    $("age-key").hidden = renderer.layer !== "age";
    $("light-key").hidden = renderer.layer !== "light";
    invalidate();
  };
  // `?layer=height` and friends, so a link or an embed can choose what it shows
  if (r.value === params.get("layer")) {
    r.checked = true;
    r.onchange(new Event("change"));
  }
}
$<HTMLInputElement>("opt-places").onchange = (e) => {
  showPlaces = (e.target as HTMLInputElement).checked;
  invalidate();
};
$<HTMLInputElement>("opt-grid").onchange = (e) => {
  chunkGrid = (e.target as HTMLInputElement).checked;
  invalidate();
};
const overIt: [string, (on: boolean) => void][] = [
  ["opt-players", (on) => (showPlayers = on)],
  ["opt-monsters", (on) => (showMonsters = on)],
  ["opt-creatures", (on) => (showCreatures = on)],
  ["opt-things", (on) => (showThings = on)],
  ["opt-below", (on) => (showBelow = on)],
  ["opt-containers", (on) => (showContainers = on)],
  ["opt-project", (on) => (showAreas = on)],
  ["opt-design", (on) => (showDesign = on)],
  ["opt-routes", (on) => (showRoutes = on)],
];
// what the viewer switched off stays off the next time they open the map
const hiddenMarks = new Set((recall("spectators.hidden") ?? "").split(",").filter(Boolean));
for (const [id, set] of overIt) {
  const box = $<HTMLInputElement>(id);
  if (hiddenMarks.has(id)) {
    box.checked = false;
    set(false);
  }
  box.onchange = (e) => {
    const on = (e.target as HTMLInputElement).checked;
    set(on);
    if (on) hiddenMarks.delete(id);
    else hiddenMarks.add(id);
    remember("spectators.hidden", [...hiddenMarks].join(","));
    if (selected?.type === "entity" && !wanted(selected.item)) select(null);
    if (selected?.type === "container" && !showContainers) select(null);
    renderPanel();
    invalidate();
  };
}
function setFollow(on: boolean): void {
  follow = on;
  $<HTMLInputElement>("opt-follow").checked = on;
  renderFollow();
  if (on && view3d && subject?.dimension === dim) return invalidate(); // the eye glides there
  if (on && subject && world && subject.world === world.id) {
    if (subject.dimension !== dim) void openDimension(subject.dimension, { x: subject.x, z: subject.z, scale: camera.scale });
    else setCamera({ ...camera, x: subject.x, z: subject.z }, { keepFollow: true });
  }
}
$<HTMLInputElement>("opt-follow").onchange = (e) => setFollow((e.target as HTMLInputElement).checked);
$<HTMLInputElement>("opt-follow").checked = follow;
$("embed").onclick = (e) => copy(`<iframe src="${location.origin}${location.pathname}?embed&amp;world=${encodeURIComponent(world?.id ?? "")}${formatHash(dim, camera)}" width="800" height="500" style="border:0" loading="lazy" title="World map"></iframe>`, e.currentTarget as HTMLButtonElement);

const tabs: Record<Tab, HTMLElement> = { found: $("tab-found"), pins: $("tab-pins"), explore: $("tab-explore"), project: $("tab-project") };
for (const [name, button] of Object.entries(tabs) as [Tab, HTMLElement][]) {
  button.onclick = () => {
    tab = name;
    for (const [n, b] of Object.entries(tabs)) b.setAttribute("aria-selected", String(n === name));
    renderPanel();
    if (name === "explore") void refreshNear();
  };
}
$<HTMLInputElement>("search").oninput = (e) => {
  query = (e.target as HTMLInputElement).value;
  renderPanel();
};
$<HTMLInputElement>("search").onkeydown = (e) => {
  if (e.key === "Enter") $("panel").querySelector<HTMLButtonElement>(".places button")?.click();
};
$("fold").onclick = () => {
  setSide(false);
  $("unfold").focus();
};
$("unfold").onclick = () => {
  setSide(true);
  $("fold").focus();
};
$("grip").onclick = () => setSide(document.body.classList.contains("side-closed"));
// typing in the search field of a shut sheet opens it: the answers are in it
$<HTMLInputElement>("search").onfocus = () => {
  if (narrow.matches) setSide(true);
};
// The shut sheet's height, for what sits just above it (the card, the way back to everything).
new ResizeObserver(() => {
  if (narrow.matches && document.body.classList.contains("side-closed")) document.body.style.setProperty("--sheet", `${$("side").offsetHeight}px`);
}).observe($("side"));
$<HTMLSelectElement>("dimension").onchange = (e) => void openDimension((e.target as HTMLSelectElement).value);
window.addEventListener("hashchange", () => {
  const h = parseHash(location.hash);
  if (!h) return;
  if (h.dim !== dim && world?.dimensions.some((d) => d.id === h.dim)) void openDimension(h.dim, h.camera);
  else setCamera(h.camera);
});
new ResizeObserver(resize).observe(mapEl);

// ---------------------------------------------------------------- start

async function start(): Promise<void> {
  document.body.classList.toggle("embed", embedded);
  if (embedded) {
    const full = $<HTMLAnchorElement>("open-full");
    full.hidden = false;
    const fullUrl = new URL(location.href);
    fullUrl.searchParams.delete("embed");
    full.href = fullUrl.href;
  }
  // on a narrow screen the map comes first: the sheet starts shut
  setSide(!narrow.matches && !embedded);
  resize();
  requestAnimationFrame(frame);
  try {
    info = await api.info();
    showArchiveHealth(info.archive);
    realView();
    if (info.status) void api.status().then(showStatus, () => {});
    if (info.activity) void api.activity().then(showActivity, () => showActivity(null));
  } catch (e) {
    notice.replaceChildren(el("h2", { textContent: "The map server isn't answering" }), el("p", { textContent: `${e instanceof Error ? e.message : String(e)}. Check that spectators is running, then reload.` }));
    notice.hidden = false;
    return;
  }
  useHeads(info.heads, invalidate);
  useItems(info.items);
  // the key in the layers shows a face where the map does
  for (const [row, kind] of [
    ["monster", "zombie"],
    ["creature", "cow"],
    ["below", "spider"],
  ] as const) {
    const url = headUrl(mobSkin(kind));
    const key = document.querySelector<HTMLElement>(`#layers .key.${row}`);
    if (!url || !key) continue;
    const face = el("img", { src: url, alt: "" });
    face.onerror = () => face.remove();
    if (row === "below") face.style.opacity = "0.5";
    key.replaceChildren(face);
  }
  if (info.join && !embedded) {
    const address = info.join;
    $("join-address").textContent = address;
    $("join-how").textContent = `Java Edition ${info.version}. Add it as a server: you arrive in a lobby with a portal to each player.`;
    $<HTMLButtonElement>("join-copy").onclick = (e) => copy(address, e.currentTarget as HTMLButtonElement);
    $("join").hidden = false;
  }
  world = info.worlds.find((w) => w.id === params.get("world")) ?? info.worlds.find((w) => w.current) ?? info.worlds[0] ?? null;
  const worlds = $<HTMLSelectElement>("world");
  function showWorlds(known: World[]): void {
    worlds.hidden = known.length < 2;
    worlds.replaceChildren(...known.map((w) => el("option", { value: w.id, textContent: w.id })));
    worlds.value = world?.id ?? "";
  }
  showWorlds(info.worlds);
  let loadingWorlds = false;
  async function discoverWorld(id: string): Promise<void> {
    if (loadingWorlds || info?.worlds.some((w) => w.id === id)) return;
    loadingWorlds = true;
    try {
      info = await api.info();
      showWorlds(info.worlds);
      if (!world && info.worlds.some((w) => w.dimensions.length)) location.reload();
    } finally {
      loadingWorlds = false;
    }
  }
  worlds.onchange = () => {
    const url = new URL(location.href);
    url.searchParams.set("world", worlds.value);
    url.searchParams.delete("pin");
    url.hash = "";
    location.assign(url);
  };
  if (!world || !world.dimensions.length) {
    world = null;
    notice.replaceChildren(
      el("h2", { textContent: "No world yet" }),
      el("p", { textContent: "This map draws itself from what a player sees. Connect a feeder (the Fabric mod or a mineflayer bot) and play: the chunks they load appear here and stay." }),
    );
    notice.hidden = false;
  }
  const [b, palette] = await Promise.all([api.blocks().catch(() => null), api.palette().catch(() => null)]);
  if (b) {
    blocks = b;
    stateBlock = new Uint16Array(b.counts.reduce((a, c) => a + c, 0));
    let at = 0;
    b.counts.forEach((count, i) => {
      stateBlock!.fill(i, at, at + count);
      at += count;
    });
  }
  if (palette) {
    paletteData = palette;
    renderer.setPalette(palette);
    relief?.setPalette(palette);
  }
  api.events({
    subjects(list) {
      subjects = list;
      const heard = performance.now();
      for (const p of list) glides.set(p.name, [p.x, p.y, p.z, p.yaw], heard);
      glides.keep(new Set(list.map((p) => p.name)));
      const local = list.filter((p) => p.world === world?.id);
      const s = local.find((p) => p.name === subject?.name && p.live) ?? local.find((p) => p.live) ?? local[0] ?? null;
      subject = s;
      if (s && world && follow && s.world === world.id) {
        if (s.dimension !== dim) void openDimension(s.dimension, { x: s.x, z: s.z, scale: camera.scale });
        else {
          if (!view3d) camera = { ...camera, x: s.x, z: s.z };
          clearTimeout(hashTimer);
          hashTimer = window.setTimeout(() => void refreshNear(), 2000);
        }
      }
      for (const p of list) void discoverWorld(p.world).catch(() => {});
      // The list of people only changes when someone comes, goes or changes dimension. Positions
      // arrive ten times a second, and rebuilding the panel that often takes focus and clicks away.
      const cast = list.map((p) => [p.world, p.dimension, p.name, p.live].join("\t")).join("\n");
      if (cast !== people) {
        people = cast;
        renderFollow();
        if (tab === "found") renderPanel();
      }
      // following on the flat map moves the land; otherwise only the marks over it
      if (follow && !view3d) invalidate();
      else touch();
    },
    entities(delta) {
      const players = delta ? entities.apply(delta, performance.now()) : (entities.reset(), true);
      if (selected?.type === "entity" && !entities.has(selected.item.id)) select(null);
      if (players && tab !== "explore") renderPanel();
      touch();
    },
    tiles(e) {
      void discoverWorld(e.world).catch(() => {});
      if (!world || e.world !== world.id || e.dimension !== dim) return;
      const empty = tiles.count === 0;
      tiles.update(e.tiles);
      showEmpty();
      if (empty && !location.hash) fit();
      scheduleStructures();
    },
    chunk(e) {
      if (!world || e.world !== world.id || e.dimension !== dim) return;
      tiles.patch(e.x, e.z, e.seen, e.cells ? Uint8Array.from(atob(e.cells), (c) => c.charCodeAt(0)) : null);
    },
    markers(e) {
      if (world && e.world === world.id && e.dimension === dim) void loadMarkers();
    },
    containers() {
      // a subject emptying a chest changes it slot by slot: once it has settled is soon enough
      clearTimeout(containerTimer);
      containerTimer = window.setTimeout(() => void loadContainers(), 800);
    },
    carried(list) {
      carried = list.filter((k) => k.world === world?.id);
      if (query.trim().length >= 2 && tab !== "explore") renderPanel();
      if (selected?.type === "subject") select(selected);
    },
    archive: showArchiveHealth,
    status: showStatus,
    activity: showActivity,
    link(state, silent) {
      // said only when something is wrong: a map that is live says so by moving
      const mark = $("link");
      mark.hidden = state === "live";
      if (state !== "live") mark.lastElementChild!.textContent = `${state === "offline" ? "You're offline" : "Reconnecting"}: last update ${Math.round(silent / 1000)} s ago`;
    },
    resync() {
      if (info?.status) void api.status().then(showStatus, () => {});
      void api.info().then((i) => showArchiveHealth(i.archive), () => {});
      if (!world) return;
      const [w, d] = [world.id, dim];
      tiles.distrust(); // changes were missed: what is loaded is fetched again where its version moved
      void api.tiles(w, d).then(({ tiles: refs }) => world?.id === w && dim === d && tiles.update(refs), () => {});
      void loadMarkers();
      void loadContainers();
      scheduleStructures();
    },
  });
  // a writer that went quiet: its routes leave the map
  setInterval(() => {
    if (activity && performance.now() - activityHeard > ACTIVITY_STALE_MS) showActivity(null);
  }, 1_000);
  // "seen 3 minutes ago" keeps counting while nothing else changes
  setInterval(() => {
    if (tab === "found" && world && entities.players(world.id, performance.now()).some((p) => p.left !== null)) renderPanel();
    invalidate();
  }, 30_000);
  if (!world) return;
  void loadContainers();
  biomes = await api.biomes(world.id).catch(() => []);
  renderer.setBiomes(biomes);
  relief?.setBiomes(biomes);
  const dims = $<HTMLSelectElement>("dimension");
  dims.replaceChildren(...world.dimensions.map((d) => el("option", { value: d.id, textContent: named(d.name.replace(/^minecraft:/, "").replace(/^the_/, "")) })));
  dims.hidden = world.dimensions.length < 2;
  const from = parseHash(location.hash);
  const startDim = from && world.dimensions.some((d) => d.id === from.dim) ? from.dim : (world.dimensions.find((d) => d.name === "minecraft:overworld") ?? world.dimensions[0]!).id;
  // `?view=3d` opens on the land in three dimensions
  if (params.get("view") === "3d") setView3d(true);
  await openDimension(startDim, from?.dim === startDim ? from.camera : pin ? { x: pin.x, z: pin.z, scale: 2 } : undefined);
  const explore = params.get("explore");
  if (explore && info.sets.some((s) => s.name === explore)) {
    exploreSet = explore;
    exploreSpacing = info.sets.find((s) => s.name === explore)?.spacing ?? 34;
    if (!embedded) tabs.explore.click();
    else void refreshNear();
  }
}

/** Lost archive writes mean holes in the stored world: say so where everyone looking at the map sees it. */
function showArchiveHealth(health: ArchiveHealth | undefined): void {
  const warning = $("archive-warning");
  const dropped = health?.dropped ?? 0;
  warning.hidden = dropped === 0;
  if (dropped) {
    warning.textContent = `The archive can't keep up: ${dropped.toLocaleString("en")} chunk ${dropped === 1 ? "write was" : "writes were"} dropped since the server started. Those chunks are missing here until the player loads them again.`;
  }
}

let containerTimer = 0;
let structureTimer = 0;
function scheduleStructures(): void {
  if (structureTimer) return;
  structureTimer = window.setTimeout(() => {
    structureTimer = 0;
    void loadStructures();
    if (exploreSet) void refreshNear();
  }, 8000);
}

void start();
