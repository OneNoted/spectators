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
