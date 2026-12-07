import { expect, test } from "bun:test";
import { age, formatHash, levelFor, parseHash, scaleBar, tileRange, toScreen, toWorld, zoomAt } from "../src/camera";
import { key, plan } from "../src/tiles";

const size = { w: 800, h: 600 };

test("screen and world coordinates round trip", () => {
  const c = { x: -1200.5, z: 340, scale: 3 };
  const [x, z] = toWorld(c, size, 120, 77);
  const [px, py] = toScreen(c, size, x, z);
  expect(px).toBeCloseTo(120);
  expect(py).toBeCloseTo(77);
});

test("zooming keeps the block under the pointer in place", () => {
  const c = { x: 10, z: -20, scale: 1 };
  const before = toWorld(c, size, 600, 100);
  const after = toWorld(zoomAt(c, size, 600, 100, 4), size, 600, 100);
  expect(after[0]).toBeCloseTo(before[0]);
  expect(after[1]).toBeCloseTo(before[1]);
});

test("the level of detail follows device pixels", () => {
  expect(levelFor(4, 1, 6)).toBe(0);
  expect(levelFor(1, 1, 6)).toBe(0);
  expect(levelFor(0.5, 1, 6)).toBe(1);
  expect(levelFor(0.5, 2, 6)).toBe(0);
  expect(levelFor(1 / 64, 1, 4)).toBe(4);
});

test("tile ranges cover negative coordinates", () => {
  expect(tileRange({ x: 0, z: 0, scale: 1 }, size, 0)).toEqual([-1, -1, 0, 0]);
  expect(tileRange({ x: -600, z: 900, scale: 2 }, size, 1)).toEqual([-1, 0, -1, 1]);
});

test("views survive a trip through the address bar", () => {
  const h = formatHash("minecraft_overworld", { x: -12.4, z: 99.6, scale: 0.25 });
  expect(h).toBe("#minecraft_overworld/-12/100/0.25");
  expect(parseHash(h)).toEqual({ dim: "minecraft_overworld", camera: { x: -12, z: 100, scale: 0.25 } });
  expect(parseHash("#nonsense")).toBeNull();
  expect(parseHash("#a/1/x")).toBeNull();
});

test("scale bars are round", () => {
  expect(scaleBar(1, 120).blocks).toBe(100);
  expect(scaleBar(0.01, 120).blocks).toBe(10000);
  expect(scaleBar(8, 120).blocks).toBe(10);
});

test("ages read naturally", () => {
  expect(age(20)).toBe("just now");
  expect(age(3600 * 5)).toBe("5 hours ago");
  expect(age(86400)).toBe("1 day ago");
  expect(age(86400 * 70)).toBe("2 months ago");
});

test("a tile that isn't loaded yet shows its nearest loaded ancestor, coarsest first", () => {
  const exists = new Set([key(0, 0, 0), key(0, 1, 0), key(1, 0, 0), key(2, 0, 0)]);
  const loaded = new Map([
    [key(0, 0, 0), "fine"],
    [key(2, 0, 0), "coarse"],
  ]);
  const { draw, missing } = plan(
    [0, 0, 1, 1],
    0,
    2,
    (k) => exists.has(k),
    (k) => loaded.get(k),
  );
  expect(draw).toEqual(["coarse", "fine"]);
  // (1,0) exists but isn't loaded; (0,1) and (1,1) were never seen and draw nothing
  expect(missing).toEqual([[0, 1, 0]]);
});
