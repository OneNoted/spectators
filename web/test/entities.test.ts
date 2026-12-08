import { expect, test } from "bun:test";
import { Entities, type Entity } from "../src/entities";

const entity = (id: number, over: Partial<Entity> = {}): Entity => ({
  id,
  world: "w",
  dimension: "minecraft_overworld",
  kind: "zombie",
  class: "monster",
  name: null,
  x: 0,
  y: 64,
  z: 0,
  by: "bot-a",
  left: null,
  ...over,
});

test("an entity glides from where it is to where it was last reported", () => {
  const e = new Entities();
  expect(e.apply({ add: [entity(1)], move: [], gone: [] }, 0)).toBe(false);
  expect(e.moving(0)).toBe(false);

  expect(e.apply({ add: [], move: [[1, 4, 64, -2]], gone: [] }, 1000)).toBe(false);
  expect(e.moving(1500)).toBe(true);
  const [half] = e.in("w", "minecraft_overworld", 1500);
  expect([half!.x, half!.z]).toEqual([2, -1]);

  // the next report arrives before it got there: it carries on from where it is
  e.apply({ add: [], move: [[1, 2, 64, 3]], gone: [] }, 1500);
  expect(e.in("w", "minecraft_overworld", 1500)[0]!.x).toBe(2);
  const [there] = e.in("w", "minecraft_overworld", 9000);
  expect([there!.x, there!.z]).toEqual([2, 3]);
  expect(e.moving(9000)).toBe(false);
});

test("a teleport is not drawn as a walk", () => {
  const e = new Entities();
  e.apply({ add: [entity(1)], move: [], gone: [] }, 0);
  e.apply({ add: [], move: [[1, 500, 70, 0]], gone: [] }, 1000);
  expect(e.in("w", "minecraft_overworld", 1000)[0]!.x).toBe(500);
  expect(e.moving(1001)).toBe(false);
});

test("entities are listed by dimension, and leave when the server says so", () => {
  const e = new Entities();
  e.apply({ add: [entity(1), entity(2, { dimension: "minecraft_the_nether" }), entity(3, { world: "other" })], move: [], gone: [] }, 0);
  expect(e.in("w", "minecraft_overworld", 0).map((x) => x.id)).toEqual([1]);
  expect(e.apply({ add: [], move: [[1, 1, 64, 1]], gone: [1, 9] }, 10)).toBe(false);
  expect(e.in("w", "minecraft_overworld", 10)).toEqual([]);
  expect(e.has(2) && !e.has(1)).toBe(true);
  e.reset();
  expect(e.has(2)).toBe(false);
});

test("players in view come before those last seen, the most recent first", () => {
  const e = new Entities();
  const player = (id: number, name: string, left: number | null) => entity(id, { kind: "player", class: "player", name, left });
  expect(e.apply({ add: [player(1, "old", 100), entity(2), player(3, "here", null), player(4, "recent", 900)], move: [], gone: [] }, 0)).toBe(true);
  expect(e.players("w", 0).map((p) => p.name)).toEqual(["here", "recent", "old"]);
  // a player who leaves view is introduced again under the same id, as last seen
  e.apply({ add: [player(3, "here", 950)], move: [], gone: [] }, 10);
  expect(e.players("w", 0).map((p) => p.name)).toEqual(["here", "recent", "old"]);
  expect(e.players("w", 0)[0]!.left).toBe(950);
  // someone in a dimension that isn't on screen is still where they were last reported
  e.apply({ add: [player(5, "below", null)], move: [], gone: [] }, 20);
  e.apply({ add: [], move: [[5, 40, 64, -8]], gone: [] }, 30);
  expect(e.players("w", 5000).find((p) => p.name === "below")!.x).toBe(40);
  expect(e.apply({ add: [], move: [], gone: [2] }, 20)).toBe(false);
  expect(e.apply({ add: [], move: [], gone: [1] }, 20)).toBe(true);
});

test("someone watched glides between two reports and turns the short way", () => {
  const { Glides } = require("../src/entities") as typeof import("../src/entities");
  const g = new Glides(100);
  g.set("bot-a", [0, 64, 0, 350], 0);
  expect(g.at("bot-a", 0)).toEqual([0, 64, 0, 350]);
  g.set("bot-a", [2, 64, 0, 10], 1000);
  expect(g.at("bot-a", 1050)).toEqual([1, 64, 0, 360]); // halfway, through north and not back round
  expect(g.moving(1050) && !g.moving(1200)).toBe(true);
  expect(g.at("bot-a", 5000)).toEqual([2, 64, 0, 370]);
  // a teleport is not walked
  g.set("bot-a", [500, 64, 0, 0], 6000);
  expect(g.at("bot-a", 6001)![0]).toBe(500);
  expect(g.at("nobody", 0)).toBeNull();
});
