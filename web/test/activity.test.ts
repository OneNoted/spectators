import { expect, test } from "bun:test";
import { away, OFF_ROUTE, onRoute, strokes, wording, type Doing } from "../src/activity";

const flat = (x: number, _y: number, z: number): [number, number] => [x, z];

test("the route ahead is a line per run of steps of one kind, each starting where the last ended", () => {
  const d: Doing = {
    name: "bot-a",
    at: 1,
    route: [
      [0, 64, 0, "walk"],
      [1, 64, 0, "walk"],
      [2, 64, 0, "walk"],
      [3, 64, 0, "dig"],
      [4, 64, 0, "dig"],
      [5, 65, 0, "jump"],
    ],
  };
  const out = strokes(d, flat, () => 64);
  const lines = out.filter((s) => !s.ring);
  expect(lines.map((s) => s.colour)).toEqual(["paper", "monster", "player"]);
  // what lies behind the subject is not drawn: the first line starts at the cell it is on
  expect(lines[0]!.points).toEqual([[1.5, 0.5], [2.5, 0.5]]);
  expect(lines[1]!.points).toEqual([[2.5, 0.5], [3.5, 0.5], [4.5, 0.5]]);
  expect(lines[2]!.points).toEqual([[4.5, 0.5], [5.5, 0.5]]);
  // no target was named: a route's end is not taken for one
  expect(out.some((s) => s.ring)).toBe(false);
});

test("a named target is marked even without a route, and a step with no kind is a walk", () => {
  const out = strokes({ name: "bot-a", target: [10, 70, -4], route: [[0, 64, 0], [1, 64, 0]] }, flat, () => 64);
  expect(out.map((s) => [s.colour, !!s.ring])).toEqual([["paper", false], ["subject", true]]);
  expect(out[1]!.points).toEqual([[10.5, -3.5]]);
});

test("a work area is a closed outline that includes both of its corners and lies on the ground", () => {
  const heights: number[] = [];
  const out = strokes({ name: "bot-a", area: [8, 4, 0, 0] }, (x, y, z) => (heights.push(y), [x, z]), (x) => 60 + x);
  expect(out).toHaveLength(1);
  const { points, fill, dash } = out[0]!;
  expect(points[0]).toEqual([0, 0]);
  expect(points[points.length - 1]).toEqual([0, 0]);
  expect(points).toContainEqual([9, 5]);
  expect(fill).toBeGreaterThan(0);
  expect(dash).toBeDefined();
  expect(Math.max(...heights)).toBeCloseTo(70.1);
});

test("a line is cut where a point can't be placed, and a lone point is not a line", () => {
  const behind = (x: number, _y: number, z: number): [number, number] | null => (x === 2 ? null : [x, z]);
  const out = strokes({ name: "bot-a", trail: [[0, 64, 0], [1, 64, 0], [2, 64, 0], [3, 64, 0], [4, 64, 0], [5, 64, 0]] }, behind, () => 64);
  expect(out.map((s) => s.points.length)).toEqual([2, 3]);
  expect(strokes({ name: "bot-a", trail: [[0, 64, 0]] }, flat, () => 64)).toEqual([]);
});

test("the words change with the state, not with every step", () => {
  const route = Array.from({ length: 40 }, (_, i): [number, number, number] => [i, 64, 0]);
  const said = (d: Partial<Doing>) => wording({ subjects: [{ name: "bot-a", state: "walking", route, ...d }] });
  expect(said({ at: 1 })).toBe(said({ at: 2 }));
  expect(said({ at: 1 })).not.toBe(said({ at: 25 }));
  expect(said({ at: 1 })).not.toBe(said({ at: 1, state: "digging" }));
  expect(wording(null)).toBe("[]");
});

const long: Doing = { name: "bot-a", at: 2, route: Array.from({ length: 30 }, (_, i): [number, number, number, "walk"] => [i, 64, 0, "walk"]) };

test("the route starts at the subject's marker, wherever the file thought it was", () => {
  // the file says cell 2; the subject has run on to cell 9 since
  expect(onRoute(long, [9.4, 64, 0.5])).toBe(9);
  const out = strokes(long, flat, () => 64, [9.4, 64, 0.5]);
  expect(out).toHaveLength(1);
  expect(out[0]!.points[0]).toEqual([9.4, 0.5]);
  expect(out[0]!.points[1]).toEqual([10.5, 0.5]);
  // and when the file is ahead of it, the cells between are still to come
  expect(onRoute({ ...long, at: 12 }, [8.5, 64, 0.5])).toBe(8);
});

test("a subject that has left its route has no route drawn, and its trail ends at its marker", () => {
  expect(onRoute(long, [9.5, 64, OFF_ROUTE + 2])).toBe(-1);
  const out = strokes({ ...long, trail: [[0, 64, 9], [4, 64, 9]] }, flat, () => 64, [9.5, 64, 9]);
  expect(out).toHaveLength(1);
  expect(out[0]!.points).toEqual([[0, 9], [4, 9], [9.5, 9]]);
  // a floor above the route is not on it
  expect(onRoute(long, [9.5, 64 + 2 * OFF_ROUTE + 1, 0.5])).toBe(-1);
});

test("a work area is fainter and empty while its subject is somewhere else", () => {
  const d: Doing = { name: "bot-a", area: [0, 0, 15, 15] };
  expect(away(d, [8, 64, 8])).toBe(false);
  expect(away(d, [17.5, 64, 8])).toBe(false); // a step outside is still at work
  expect(away(d, [30, 64, 8])).toBe(true);
  const [here] = strokes(d, flat, () => 64, [8, 64, 8]);
  const [gone] = strokes(d, flat, () => 64, [30, 64, 8]);
  expect(here!.fill).toBeGreaterThan(0);
  expect(gone!.fill).toBeUndefined();
  expect(gone!.alpha).toBeLessThan(here!.alpha);
});
