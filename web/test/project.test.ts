import { expect, test } from "bun:test";
import { percent, share, sparkPath } from "../src/project";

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
