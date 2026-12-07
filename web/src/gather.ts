// Many of the same thing in one place read as one thing and a number: forty cows in a pen are a
// cow and "40", not forty heads on top of each other.

export interface Point<T> {
  x: number;
  y: number;
  /** Only points of the same group are drawn as one. */
  group: string;
  item: T;
}
export interface Spot<T> {
  /** The middle of everything gathered here. */
  x: number;
  y: number;
  group: string;
  items: T[];
}

/** Gather points of the same group that are within `reach` of the first one found there. The
 * order of the points decides who that is, so the same points in the same order give the same spots. */
export function gather<T>(points: Point<T>[], reach: number): Spot<T>[] {
  const spots: (Spot<T> & { ax: number; ay: number })[] = [];
  const cells = new Map<string, number[]>();
  const cell = (x: number, y: number): string => `${Math.floor(x / reach)},${Math.floor(y / reach)}`;
  for (const p of points) {
    let home = -1;
    search: for (let dx = -1; dx <= 1; dx++) {
      for (let dy = -1; dy <= 1; dy++) {
        for (const i of cells.get(cell(p.x + dx * reach, p.y + dy * reach)) ?? []) {
          const s = spots[i]!;
          if (s.group === p.group && Math.hypot(s.ax - p.x, s.ay - p.y) <= reach) {
            home = i;
            break search;
          }
        }
      }
    }
    if (home < 0) {
      const key = cell(p.x, p.y);
      cells.set(key, [...(cells.get(key) ?? []), spots.length]);
      spots.push({ x: p.x, y: p.y, ax: p.x, ay: p.y, group: p.group, items: [p.item] });
      continue;
    }
    const s = spots[home]!;
    const n = s.items.length;
    s.x = (s.x * n + p.x) / (n + 1);
    s.y = (s.y * n + p.y) / (n + 1);
    s.items.push(p.item);
  }
  return spots.map(({ x, y, group, items }) => ({ x, y, group, items }));
}
