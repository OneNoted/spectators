import { expect, test } from "bun:test";
import { gather } from "../src/gather";
import { mobSkin } from "../src/mobs";

const at = (x: number, y: number, group = "cow", item = `${group}@${x},${y}`) => ({ x, y, group, item });

test("the same kind in one place is one spot, in the middle of them", () => {
  const spots = gather([at(100, 100), at(104, 100), at(108, 104)], 20);
  expect(spots).toHaveLength(1);
  expect(spots[0]!.items).toHaveLength(3);
  expect([spots[0]!.x, Math.round(spots[0]!.y * 100) / 100]).toEqual([104, 101.33]);
});

test("another kind in the same place stays apart, and so does the same kind further off", () => {
  const spots = gather([at(100, 100), at(102, 100, "zombie"), at(160, 100)], 20);
  expect(spots.map((s) => [s.group, s.items.length])).toEqual([
    ["cow", 1],
    ["zombie", 1],
    ["cow", 1],
  ]);
});

test("a spot is found across the edge of a cell, and a long row doesn't become one spot", () => {
  // 19 and 21 are in different cells of 20
  expect(gather([at(19, 0), at(21, 0)], 20)).toHaveLength(1);
  // each is within reach of its neighbour, but not of the first
  const row = gather([at(0, 0), at(15, 0), at(30, 0), at(45, 0)], 20);
  expect(row.map((s) => s.items.length)).toEqual([2, 2]);
});

test("a creature borrows the face of a skin that looks like it, and relatives share one", () => {
  expect(mobSkin("zombie")).toMatch(/^[0-9a-f]{60,64}$/);
  expect(mobSkin("stray")).toBe(mobSkin("skeleton"));
  expect(mobSkin("axolotl")).toBeNull();
  // names every object has are not kinds of creature
  expect(mobSkin("constructor")).toBeNull();
});
