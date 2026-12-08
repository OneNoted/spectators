import { expect, test } from "bun:test";
import { designPixels, percent, rgb, share, sparkPath } from "../src/project";

test("progress is a share of one, whatever the file says", () => {
  expect(share({ done: 50, total: 200 })).toBe(0.25);
  expect(share({ done: 300, total: 200 })).toBe(1);
  expect(share({ done: -5, total: 200 })).toBe(0);
  expect(share({ done: 0, total: 0 })).toBe(1);
  expect(share(undefined)).toBeNull();
  expect(share({ done: Number.NaN, total: 10 })).toBeNull();
});

test("a percentage only says 100 when it is done", () => {
  expect(percent(0.4137)).toBe("41.3%");
  expect(percent(0.9999)).toBe("99.9%");
  expect(percent(1)).toBe("100%");
});

test("a history is drawn from left to right with its largest value at the top", () => {
  expect(sparkPath([0, 10, 5], 100, 20)).toBe("M0.0 19.0L50.0 1.0L100.0 10.0");
  expect(sparkPath([7], 100, 20)).toBe("");
  expect(sparkPath([0, 0, 0], 100, 20)).toBe("M0.0 19.0L50.0 19.0L100.0 19.0");
});

test("a design is painted from above, a pixel a column, clear where it says nothing", () => {
  expect(rgb("#102030")).toEqual([16, 32, 48]);
  expect(rgb("nonsense")).toEqual([0, 0, 0]);
  const px = designPixels({ x0: 0, z0: 0, rows: [[64, 64, null], [64, 64, 64]], tops: [[null, 68, null], [null, null, null]], cover: [[0, 1, null], [0, null, 0]], colours: ["#646464", "#00c800"] })!;
  expect([px.width, px.height]).toEqual([3, 2]);
  const at = (x: number, z: number) => [...px.data.slice((z * 3 + x) * 4, (z * 3 + x) * 4 + 4)];
  expect(at(0, 0)).toEqual([100, 100, 100, 255]);
  expect(at(1, 0)[1]).toBeGreaterThan(200); // a tree's crown stands above its western neighbour: lit
  expect(at(2, 0)).toEqual([0, 0, 0, 0]); // no say
  expect(at(1, 1)).toEqual([0, 0, 0, 0]); // ground with no colour of its own
  expect(designPixels({ x0: 0, z0: 0, rows: [[64]] })).toBeNull();
});
