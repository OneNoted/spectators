// What the feeds see right now: other players and the creatures around them (the `entities` events
// of /api/events). The server says where each one is once a second; between two reports they glide.

/** How the map draws an entity. */
export type EntityClass = "player" | "monster" | "creature" | "item" | "vehicle";
export interface Entity {
  id: number;
  /** A player's profile id; creatures and things come without one. */
  uuid?: string | null;
  world: string;
  dimension: string;
  /** The entity type, like `zombie`. */
  kind: string;
  class: EntityClass;
  name: string | null;
  x: number;
  y: number;
  z: number;
  /** The feed that sees it, or saw it last. */
  by: string;
  /** When it left every feed's view (unix seconds): only players are kept after that. */
  left: number | null;
}
/** One `entities` event: who is new (or whose standing changed), who moved, and who is gone. */
export interface EntityDelta {
  add: Entity[];
  move: [id: number, x: number, y: number, z: number][];
  gone: number[];
}

/** The time between two reports, which a move is spread over. */
const GLIDE = 1000;
/** Further than this in one report is a teleport, not a walk. */
const JUMP = 24;

type Point = [number, number, number];
interface Tracked {
  entity: Entity;
  from: Point;
  to: Point;
  since: number;
}

export class Entities {
  private all = new Map<number, Tracked>();
  private until = 0;

  /** Take in an event at `now` (milliseconds on any steady clock). True if a player came, left or changed standing. */
  apply(delta: EntityDelta, now: number): boolean {
    let players = false;
    for (const id of delta.gone) {
      players ||= this.all.get(id)?.entity.class === "player";
      this.all.delete(id);
    }
    for (const e of delta.add) {
      const at: Point = [e.x, e.y, e.z];
      // someone already known keeps their object, so a selection stays on them
      const entity = Object.assign(this.all.get(e.id)?.entity ?? e, e);
      this.all.set(e.id, { entity, from: at, to: at, since: now });
      players ||= e.class === "player";
    }
    for (const [id, x, y, z] of delta.move) {
      const t = this.all.get(id);
      if (!t) continue;
      const here = this.place(t, now);
      const far = Math.hypot(x - here[0], y - here[1], z - here[2]) > JUMP;
      t.from = far ? [x, y, z] : here;
      t.to = [x, y, z];
      t.since = now;
      if (!far) this.until = now + GLIDE;
    }
    return players;
  }

  /** A new stream introduces everyone again, under new ids. */
  reset(): void {
    this.all.clear();
    this.until = 0;
  }

  /** Whether anyone is still on their way to where they were last reported. */
  moving(now: number): boolean {
    return now < this.until;
  }
  has(id: number): boolean {
    return this.all.has(id);
  }

  /** Everyone in a dimension, where they are at `now`. The objects stay the same from call to call. */
  in(world: string, dimension: string, now: number): Entity[] {
    const out: Entity[] = [];
    for (const t of this.all.values()) {
      if (t.entity.world !== world || t.entity.dimension !== dimension) continue;
      [t.entity.x, t.entity.y, t.entity.z] = this.place(t, now);
      out.push(t.entity);
    }
    return out;
  }
  /** The players of a world, in every dimension, where they are at `now`: those in view first, then the most recently seen. */
  players(world: string, now: number): Entity[] {
    const out: Entity[] = [];
    for (const t of this.all.values()) {
      if (t.entity.class !== "player" || t.entity.world !== world) continue;
      [t.entity.x, t.entity.y, t.entity.z] = this.place(t, now);
      out.push(t.entity);
    }
    return out.sort((a, b) => (b.left ?? Infinity) - (a.left ?? Infinity) || (a.name ?? "").localeCompare(b.name ?? ""));
  }

  private place(t: Tracked, now: number): Point {
    const k = Math.min(1, Math.max(0, (now - t.since) / GLIDE));
    return [0, 1, 2].map((i) => t.from[i]! + (t.to[i]! - t.from[i]!) * k) as Point;
  }
}

/** Where someone is shown between two reports of where they are: gliding from the one to the
 * other, turning the short way, so ten reports a second read as walking and not as hops. */
export class Glides {
  private all = new Map<string, { from: number[]; to: number[]; since: number }>();
  /** How long a glide takes: a little more than the time between two reports. */
  constructor(private span = 140) {}
  /** A report: `[x, y, z, yaw in degrees]`. Far jumps (a teleport, another dimension) aren't glided. */
  set(key: string, to: [number, number, number, number], now: number): void {
    const here = this.at(key, now);
    const far = !here || Math.hypot(to[0] - here[0], to[1] - here[1], to[2] - here[2]) > 12;
    this.all.set(key, { from: far ? to : here, to, since: now });
  }
  at(key: string, now: number): [number, number, number, number] | null {
    const g = this.all.get(key);
    if (!g) return null;
    const k = Math.min(1, Math.max(0, (now - g.since) / this.span));
    const turn = ((((g.to[3]! - g.from[3]!) % 360) + 540) % 360) - 180;
    return [g.from[0]! + (g.to[0]! - g.from[0]!) * k, g.from[1]! + (g.to[1]! - g.from[1]!) * k, g.from[2]! + (g.to[2]! - g.from[2]!) * k, g.from[3]! + turn * k];
  }
  moving(now: number): boolean {
    for (const g of this.all.values()) if (now - g.since < this.span) return true;
    return false;
  }
  keep(keys: Set<string>): void {
    for (const k of this.all.keys()) if (!keys.has(k)) this.all.delete(k);
  }
}
