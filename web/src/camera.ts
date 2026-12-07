// The view: which block is at the centre of the screen, and how many screen pixels a block takes.

export const TILE = 512;
export const MIN_SCALE = 1 / 512;
export const MAX_SCALE = 48;

export interface Camera {
  x: number;
  z: number;
  /** CSS pixels per block. */
  scale: number;
}
export interface Size {
  w: number;
  h: number;
}

export const clampScale = (s: number): number => Math.min(MAX_SCALE, Math.max(MIN_SCALE, s));

export function toWorld(c: Camera, size: Size, px: number, py: number): [number, number] {
  return [c.x + (px - size.w / 2) / c.scale, c.z + (py - size.h / 2) / c.scale];
}
export function toScreen(c: Camera, size: Size, x: number, z: number): [number, number] {
  return [(x - c.x) * c.scale + size.w / 2, (z - c.z) * c.scale + size.h / 2];
}
/** Zoom by `factor`, keeping the block under screen point (px, py) where it is. */
export function zoomAt(c: Camera, size: Size, px: number, py: number, factor: number): Camera {
  const scale = clampScale(c.scale * factor);
  const [wx, wz] = toWorld(c, size, px, py);
  return { x: wx - (px - size.w / 2) / scale, z: wz - (py - size.h / 2) / scale, scale };
}
/** World bounds on screen: [x0, z0, x1, z1]. */
export function bounds(c: Camera, size: Size): [number, number, number, number] {
  const [x0, z0] = toWorld(c, size, 0, 0);
  const [x1, z1] = toWorld(c, size, size.w, size.h);
  return [x0, z0, x1, z1];
}
/** The tile level whose texels are closest to one device pixel without being coarser than two. */
export function levelFor(scale: number, dpr: number, maxLevel: number): number {
  const texelsPerBlock = scale * dpr;
  return Math.min(maxLevel, Math.max(0, Math.ceil(Math.log2(1 / texelsPerBlock) - 0.5)));
}
/** Tiles of `level` that touch the screen, as [x0, z0, x1, z1] inclusive tile coordinates. */
export function tileRange(c: Camera, size: Size, level: number): [number, number, number, number] {
  const span = TILE * 2 ** level;
  const [x0, z0, x1, z1] = bounds(c, size);
  return [Math.floor(x0 / span), Math.floor(z0 / span), Math.floor((x1 - 1e-9) / span), Math.floor((z1 - 1e-9) / span)];
}

/** `#dimension/x/z/scale`, so a view can be linked to and embedded. */
export function formatHash(dim: string, c: Camera): string {
  return `#${dim}/${Math.round(c.x)}/${Math.round(c.z)}/${+c.scale.toPrecision(3)}`;
}
export function parseHash(hash: string): { dim: string; camera: Camera } | null {
  const parts = hash.replace(/^#/, "").split("/");
  if (parts.length < 3 || !parts[0]) return null;
  const [x, z, scale] = [Number(parts[1]), Number(parts[2]), parts[3] === undefined ? 1 : Number(parts[3])];
  if (![x, z, scale].every(Number.isFinite) || scale <= 0) return null;
  return { dim: decodeURIComponent(parts[0]), camera: { x, z, scale: clampScale(scale) } };
}

/** A round distance for the scale bar that is at most `maxPx` wide. */
export function scaleBar(scale: number, maxPx: number): { blocks: number; px: number } {
  const max = maxPx / scale;
  const pow = 10 ** Math.floor(Math.log10(max));
  const blocks = [5, 2, 1].map((m) => m * pow).find((b) => b <= max) ?? pow;
  return { blocks, px: blocks * scale };
}

export function age(seconds: number): string {
  if (seconds < 90) return "just now";
  const units: [number, string][] = [
    [86400 * 365, "year"],
    [86400 * 30, "month"],
    [86400, "day"],
    [3600, "hour"],
    [60, "minute"],
  ];
  for (const [size, name] of units) {
    const n = Math.floor(seconds / size);
    if (n >= 1) return `${n} ${name}${n === 1 ? "" : "s"} ago`;
  }
  return "just now";
}
