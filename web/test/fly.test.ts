import { expect, test } from "bun:test";
import { DOUBLE_TAP_MS, FLY_SPEED, FlyKeys, flown, SPEED_RANGE, SPRINT } from "../src/fly";

const near = (got: number[], want: number[]) => got.forEach((v, i) => expect(v).toBeCloseTo(want[i]!, 6));

test("W goes where the camera faces, along the ground, and two keys are no faster than one", () => {
  const ahead = { ahead: 1, side: 0, rise: 0 };
  near(flown(ahead, 0, 10, 1), [0, 0, -10]); // facing north
  near(flown(ahead, Math.PI / 2, 10, 1), [10, 0, 0]); // facing east
  near(flown({ ahead: 0, side: 1, rise: 0 }, 0, 10, 1), [10, 0, 0]); // D, facing north: east
  const both = flown({ ahead: 1, side: 1, rise: 0 }, 0, 10, 1);
  expect(Math.hypot(both[0], both[2])).toBeCloseTo(10, 6);
  near(flown({ ahead: 1, side: 0, rise: 1 }, 0, 10, 0.5), [0, 5, -5]); // Space rises without slowing the flight
});

test("the keys held say where to go, and opposite keys cancel", () => {
  const k = new FlyKeys();
  expect(k.down("KeyW", 0)).toBe(true);
  expect(k.down("KeyQ", 0)).toBe(false);
  k.down("KeyD", 0);
  k.down("Space", 0);
  expect(k.axes()).toEqual({ ahead: 1, side: 1, rise: 1 });
  k.down("KeyS", 0);
  k.down("ShiftLeft", 0);
  expect(k.axes()).toEqual({ ahead: 0, side: 1, rise: 0 });
  k.clear();
  expect(k.moving).toBe(false);
  k.down("ArrowUp", 0);
  expect(k.axes().ahead).toBe(0);
  expect(k.axes(true).ahead).toBe(1);
});

test("a double tap of W sprints until W is let go; a held key repeating is not a tap", () => {
  const k = new FlyKeys();
  k.down("KeyW", 1000);
  k.down("KeyW", 1030, true);
  expect(k.speed()).toBe(FLY_SPEED);
  k.up("KeyW");
  k.down("KeyW", 1000 + DOUBLE_TAP_MS);
  expect(k.speed()).toBe(FLY_SPEED * SPRINT);
  k.up("KeyW");
  expect(k.speed()).toBe(FLY_SPEED);
  k.down("KeyW", 5000);
  expect(k.speed()).toBe(FLY_SPEED); // too long after the last one
});

test("Ctrl sprints only where the browser leaves Ctrl to the page", () => {
  const k = new FlyKeys();
  expect(k.down("ControlLeft", 0)).toBe(false);
  expect(k.speed()).toBe(FLY_SPEED);
  k.ctrlSafe = true;
  expect(k.speed()).toBe(FLY_SPEED * SPRINT);
});

test("the wheel changes the speed within bounds: away is faster", () => {
  const k = new FlyKeys();
  k.wheel(-100);
  expect(k.gear).toBeGreaterThan(1);
  for (let i = 0; i < 100; i++) k.wheel(-500);
  expect(k.gear).toBe(SPEED_RANGE[1]);
  for (let i = 0; i < 100; i++) k.wheel(500);
  expect(k.gear).toBe(SPEED_RANGE[0]);
});
