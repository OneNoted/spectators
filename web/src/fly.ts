// Flying a camera the way Minecraft's spectator mode does: W A S D along the ground in the
// direction faced, Space up, Shift down, faster with a double tap of W, the wheel for the speed.
// This is the keys and the arithmetic; whose camera it moves is the page's business.

/** Minecraft's flying speed in blocks a second, and what sprinting makes of it. */
export const FLY_SPEED = 10.9;
export const SPRINT = 2;
/** Two presses of W within this many milliseconds start a sprint, as in the game. */
export const DOUBLE_TAP_MS = 280;
/** The wheel turns the speed up and down between these, as a multiple of the usual. */
export const SPEED_RANGE = [0.25, 16] as const;

const MOVES = new Set(["KeyW", "KeyA", "KeyS", "KeyD", "Space", "ShiftLeft", "ShiftRight", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"]);

export interface Axes {
  /** Forward (1) or back (-1), along the ground. */
  ahead: number;
  /** Right (1) or left (-1). */
  side: number;
  /** Up (1) or down (-1). */
  rise: number;
}

/** Which keys are down, and whether that is a sprint. */
export class FlyKeys {
  readonly held = new Set<string>();
  /** Sprinting since a double tap of W; it lasts until W is let go. */
  sprinting = false;
  /** The wheel's say in the speed. */
  gear = 1;
  /** Whether Ctrl can be trusted as the sprint key: in a browser tab Ctrl+W closes the tab and no page can stop it. */
  ctrlSafe = false;
  private tapped = -Infinity;

  /** A key went down at `now` (ms). True when it is one of ours, and so not the browser's to act on. */
  down(code: string, now: number, repeat = false): boolean {
    if (code === "ControlLeft" || code === "ControlRight") {
      this.held.add(code);
      return false;
    }
    if (!MOVES.has(code)) return false;
    if (code === "KeyW" && !repeat) {
      if (now - this.tapped <= DOUBLE_TAP_MS) this.sprinting = true;
      this.tapped = now;
    }
    this.held.add(code);
    return true;
  }
  up(code: string): void {
    this.held.delete(code);
    if (code === "KeyW") this.sprinting = false;
  }
  /** Nothing is held any more: the window lost the keyboard, and the key-ups with it. */
  clear(): void {
    this.held.clear();
    this.sprinting = false;
  }
  private on(...codes: string[]): number {
    return Number(codes.some((c) => this.held.has(c)));
  }
  /** Where the held keys lead. Arrow keys count as W A S D when `arrows` is set. */
  axes(arrows = false): Axes {
    return {
      ahead: this.on("KeyW", ...(arrows ? ["ArrowUp"] : [])) - this.on("KeyS", ...(arrows ? ["ArrowDown"] : [])),
      side: this.on("KeyD", ...(arrows ? ["ArrowRight"] : [])) - this.on("KeyA", ...(arrows ? ["ArrowLeft"] : [])),
      rise: this.on("Space") - this.on("ShiftLeft", "ShiftRight"),
    };
  }
  get moving(): boolean {
    const a = this.axes(true);
    return a.ahead !== 0 || a.side !== 0 || a.rise !== 0;
  }
  /** Blocks a second right now, from a usual speed of `base`. */
  speed(base = FLY_SPEED): number {
    const ctrl = this.ctrlSafe && (this.held.has("ControlLeft") || this.held.has("ControlRight"));
    return base * this.gear * (this.sprinting || ctrl ? SPRINT : 1);
  }
  /** The wheel: away from you is faster. `delta` is the wheel's own, in pixels. */
  wheel(delta: number): void {
    this.gear = Math.min(SPEED_RANGE[1], Math.max(SPEED_RANGE[0], this.gear * Math.exp(-delta * 0.0015)));
  }
}

/** How far the keys carry a camera facing `yaw` in `dt` seconds: blocks east, up and south.
 * `yaw` is in radians, 0 facing north (towards -z), growing clockwise seen from above. Moving
 * ahead never climbs or dives, whatever the camera's tilt: that is Space and Shift, as in the game.
 * Two keys at once are no faster than one. */
export function flown(a: Axes, yaw: number, speed: number, dt: number): [number, number, number] {
  const flat = Math.hypot(a.ahead, a.side) || 1;
  const [ahead, side] = [a.ahead / flat, a.side / flat];
  const [fx, fz] = [Math.sin(yaw), -Math.cos(yaw)];
  const [rx, rz] = [Math.cos(yaw), Math.sin(yaw)];
  const d = speed * dt;
  return [(fx * ahead + rx * side) * d, a.rise * d, (fz * ahead + rz * side) * d];
}

/** Whether a key press belongs to something being typed into, and so not to the camera. */
export function typing(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  return !!el && el.dataset?.camera === undefined && (el.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(el.tagName));
}

/** A field nobody sees, for the camera's keys to land in. Extensions that steer the browser with
 * single letters (Vimium and its kin) take S and D for themselves on a page, and leave a page its
 * keys only while a text field has the keyboard: so while the map is being steered, one has. */
export function keyField(parent: HTMLElement): HTMLTextAreaElement {
  const field = document.createElement("textarea");
  field.dataset.camera = "";
  field.tabIndex = -1;
  field.setAttribute("aria-label", "Camera keys: W A S D to move");
  field.setAttribute("inputmode", "none");
  field.autocapitalize = "off";
  field.spellcheck = false;
  Object.assign(field.style, { position: "absolute", left: "0", top: "0", width: "1px", height: "1px", opacity: "0", padding: "0", border: "0", resize: "none", pointerEvents: "none" });
  // what is typed into it is not kept
  field.addEventListener("input", () => (field.value = ""));
  parent.append(field);
  return field;
}
