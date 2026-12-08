import { expect, test } from "bun:test";
import { eye, pan, project, viewProjection } from "../src/relief";

const size = { w: 800, h: 600 };
const south = { yaw: 0, pitch: 0.6, distance: 100 };

test("the eye stands south of what it looks at when it looks north, and turns clockwise", () => {
  const [x, y, z] = eye(south);
  expect([Math.abs(x) < 1e-9, y > 0, z > 0]).toEqual([true, true, true]);
  // a quarter turn clockwise, seen from above, puts it in the west
  const [wx, , wz] = eye({ ...south, yaw: Math.PI / 2 });
  expect(wx < 0 && Math.abs(wz) < 1e-6).toBe(true);
});

test("the point looked at is the middle of the screen, east is right and up is up", () => {
  const m = viewProjection(south, size.w / size.h);
  const mid = project(m, size, 0, 0, 0)!;
  expect(mid.map(Math.round)).toEqual([400, 300]);
  expect(project(m, size, 10, 0, 0)![0]).toBeGreaterThan(400);
  expect(project(m, size, 0, 10, 0)![1]).toBeLessThan(300);
  // north is further away: up the screen
  expect(project(m, size, 0, 0, -10)![1]).toBeLessThan(300);
  expect(project(m, size, 0, 300, 400)).toBeNull();
});

test("dragging moves the ground with the pointer", () => {
  const m = viewProjection(south, size.w / size.h);
  // drag right: the point looked at moves west, so what was in the middle is now right of it
  const [dx, dz] = pan(south, size, 50, 0);
  expect(dx).toBeLessThan(0);
  expect(Math.abs(dz)).toBeLessThan(1e-9);
  expect(project(m, size, -dx, 0, -dz)![0]).toBeCloseTo(450, 0);
  // drag down: the ground comes towards the eye, so the point looked at moves north
  expect(pan(south, size, 0, 50)[1]).toBeLessThan(0);
  // turned a quarter, right on the screen is south
  expect(pan({ ...south, yaw: Math.PI / 2 }, size, 50, 0)[1]).toBeLessThan(0);
});
