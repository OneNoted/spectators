// The land in three dimensions: every column of the map as a block-wide pillar, turned and tilted
// with the pointer. It is drawn from what the flat map already has (each column's top block and
// its height), so it shows the surface and nothing under it: no caves, no overhangs, and a
// cliff's side is one colour. Against a project's target surface it shows what is still to go.

import type { Biome } from "./api";
import type { Size } from "./camera";
import { biomeImage, paletteImage } from "./gl";

/** Where the eye is: turning around a point on the ground, from a distance. Angles in radians. */
export interface Orbit {
  /** 0 looks north from the south; it grows turning clockwise seen from above. */
  yaw: number;
  /** Above the horizon: a little is from the side, a right angle is from straight above. */
  pitch: number;
  distance: number;
}
/** What to show against a project's target surface. */
export type ReliefMode = "now" | "left" | "target";
/** A square of columns around the point looked at. */
export interface Region {
  /** The world block of its north-west corner. */
  x0: number;
  z0: number;
  /** Columns along a side. */
  n: number;
  /** Per column, as the map's tiles hold it: block, height bits, depth, biome under light. */
  cells: Uint16Array;
  /** Per column, four numbers: the y of the ground's top block when the project is done (`NO_TARGET` where it has
   * no say), the y of the top of whatever stands on it by then (a tree, a boulder, water), an index into the
   * design's colours for that top (-1: the colour the land has now), and a spare. */
  target: Int16Array;
  /** The design's colours, RGBA, at most 256. */
  colours: Uint8Array;
}
export const NO_TARGET = -32768;
const FOV = (40 * Math.PI) / 180;

type Mat4 = Float32Array;
function multiply(a: Mat4, b: Mat4): Mat4 {
  const out = new Float32Array(16);
  for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) out[c * 4 + r] = a[r]! * b[c * 4]! + a[4 + r]! * b[c * 4 + 1]! + a[8 + r]! * b[c * 4 + 2]! + a[12 + r]! * b[c * 4 + 3]!;
  return out;
}
/** The eye's place relative to the point it looks at. */
export function eye(o: Orbit): [number, number, number] {
  const flat = Math.cos(o.pitch) * o.distance;
  return [-Math.sin(o.yaw) * flat, Math.sin(o.pitch) * o.distance, Math.cos(o.yaw) * flat];
}
/** From blocks relative to the point looked at, to clip space. */
export function viewProjection(o: Orbit, aspect: number): Mat4 {
  const [ex, ey, ez] = eye(o);
  // the eye looks at the origin: its axes are right, up and back
  const back = [ex / o.distance, ey / o.distance, ez / o.distance] as const;
  const rl = Math.hypot(back[2], back[0]) || 1;
  const right = [back[2] / rl, 0, -back[0] / rl] as const;
  const up = [back[1] * right[2] - back[2] * right[1], back[2] * right[0] - back[0] * right[2], back[0] * right[1] - back[1] * right[0]] as const;
  const view = new Float32Array([right[0], up[0], back[0], 0, right[1], up[1], back[1], 0, right[2], up[2], back[2], 0, 0, 0, -o.distance, 1]);
  const f = 1 / Math.tan(FOV / 2);
  const [near, far] = [Math.max(0.5, o.distance * 0.05), o.distance * 4 + 1200];
  const projection = new Float32Array([f / aspect, 0, 0, 0, 0, f, 0, 0, 0, 0, (far + near) / (near - far), -1, 0, 0, (2 * far * near) / (near - far), 0]);
  return multiply(projection, view);
}
/** Where a point (relative to the one looked at) lands on a screen of `size`, or null behind the eye. */
export function project(m: Mat4, size: Size, x: number, y: number, z: number): [number, number] | null {
  const w = m[3]! * x + m[7]! * y + m[11]! * z + m[15]!;
  if (w <= 0.01) return null;
  const cx = (m[0]! * x + m[4]! * y + m[8]! * z + m[12]!) / w;
  const cy = (m[1]! * x + m[5]! * y + m[9]! * z + m[13]!) / w;
  return [(cx * 0.5 + 0.5) * size.w, (0.5 - cy * 0.5) * size.h];
}
/** The yaw that puts the eye behind someone facing `degrees` in the game's terms (0 looks south, growing clockwise from above). */
export const behind = (degrees: number): number => (degrees * Math.PI) / 180 + Math.PI;
/** A step from one angle towards another, the short way round. */
export function towards(from: number, to: number, share: number): number {
  const turn = ((((to - from) % (2 * Math.PI)) + 3 * Math.PI) % (2 * Math.PI)) - Math.PI;
  return from + turn * share;
}
/** How far a drag of (dx, dy) pixels moves the point looked at, in blocks east and south. */
export function pan(o: Orbit, size: Size, dx: number, dy: number): [number, number] {
  const perPixel = (2 * o.distance * Math.tan(FOV / 2)) / size.h;
  // the ground is seen at a slant: a pixel up the screen is further along it
  const along = (dy * perPixel) / Math.max(0.3, Math.sin(o.pitch));
  const [c, s] = [Math.cos(o.yaw), Math.sin(o.yaw)];
  // the ground follows the pointer: right on the screen is (cos, sin), up the screen is (sin, -cos)
  return [-(dx * perPixel * c) + along * s, -(dx * perPixel * s) - along * c];
}

const VS = `#version 300 es
precision highp float;
precision highp int;
precision highp usampler2D;
precision highp isampler2D;
uniform usampler2D uCells;
uniform isampler2D uTarget;
uniform int uN;
uniform int uMode;   // 0 as it is, 1 what is left (the design, with what stands above its ground see-through), 2 the design
uniform int uGhost;  // the second pass of mode 1: what stands above the target, see-through
uniform mat4 uView;
uniform vec3 uOrigin; // the region's corner, relative to the point looked at
flat out uvec4 vCell;
flat out vec3 vNormal;
flat out int vTarget;
flat out int vTop;
flat out int vPaint;   // the design's colour for this column, or -1
flat out int vDesign;  // 1 where this pass draws the design, not the land as it is
out float vY;

bool inside(ivec2 p) { return p.x >= 0 && p.y >= 0 && p.x < uN && p.y < uN; }
int top(uvec4 c) { return int(c.g) - (c.g > 32767u ? 65536 : 0); }
/** The y of a column's top block as this pass draws it. */
bool designed(ivec4 t) { return t.r != ${NO_TARGET} && uGhost == 0 && uMode != 0; }
int shown(uvec4 c, ivec4 t) { return designed(t) ? t.g : top(c); }
void main() {
  ivec2 p = ivec2(gl_InstanceID % uN, gl_InstanceID / uN);
  int k = gl_VertexID % 6;
  int corner = k == 0 ? 0 : k == 1 ? 1 : k == 3 ? 2 : k == 5 ? 3 : (k == 2 ? 2 : 1);
  vec2 c = vec2(float(corner & 1), float(corner >> 1));
  int face = gl_VertexID / 6;
  uvec4 cell = texelFetch(uCells, p, 0);
  ivec4 target = texelFetch(uTarget, p, 0);
  gl_Position = vec4(0.0, 0.0, 2.0, 1.0); // outside the view: nothing drawn
  if (cell.r == 65535u) return;
  float h = float(shown(cell, target)) + 1.0;
  vec3 pos;
  vec3 normal = vec3(0.0, 1.0, 0.0);
  if (face == 0) {
    pos = vec3(float(p.x) + c.x, h, float(p.y) + c.y);
  } else {
    ivec2 q = p + (face == 1 ? ivec2(1, 0) : ivec2(0, 1));
    if (!inside(q)) return;
    uvec4 other = texelFetch(uCells, q, 0);
    if (other.r == 65535u) return;
    ivec4 otherTarget = texelFetch(uTarget, q, 0);
    float hn = float(shown(other, otherTarget)) + 1.0;
    if (hn == h) return;
    float y = mix(min(h, hn), max(h, hn), c.y);
    pos = face == 1 ? vec3(float(p.x) + 1.0, y, float(p.y) + c.x) : vec3(float(p.x) + c.x, y, float(p.y) + 1.0);
    float side = h > hn ? 1.0 : -1.0;
    normal = face == 1 ? vec3(side, 0.0, 0.0) : vec3(0.0, 0.0, side);
    // a wall is the side of the taller column
    if (hn > h) { cell = other; target = otherTarget; }
  }
  vCell = cell;
  vNormal = normal;
  vTarget = target.r;
  vPaint = target.b;
  vDesign = designed(target) ? 1 : 0;
  vTop = top(cell);
  vY = pos.y;
  gl_Position = uView * vec4(pos + uOrigin, 1.0);
}`;

const FS = `#version 300 es
precision highp float;
precision highp int;
uniform sampler2D uPalette;
uniform sampler2D uBiomes;
uniform sampler2D uColours;
uniform int uMode;
uniform int uGhost;
uniform vec3 uHot;   // ground that is still to be cut
uniform vec3 uCool;  // ground that is still to be put back
flat in uvec4 vCell;
flat in vec3 vNormal;
flat in int vTarget;
flat in int vTop;
flat in int vPaint;
flat in int vDesign;
in float vY;
out vec4 o;
void main() {
  bool planned = vTarget != ${NO_TARGET};
  float above = planned ? vY - float(vTarget) - 1.0 : 0.0;
  if (uGhost == 1 && (!planned || vTop <= vTarget || above <= 0.001)) discard;
  float depth = float(vCell.b);
  int biome = int(vCell.a & 255u);
  vec4 pal = texelFetch(uPalette, ivec2(int(vCell.r & 255u), int(vCell.r >> 8)), 0);
  int tint = int(pal.a * 255.0 + 0.5);
  vec3 c = pal.rgb;
  if (tint == 1) c *= texelFetch(uBiomes, ivec2(biome, 0), 0).rgb * 1.32;
  if (tint == 2) c *= texelFetch(uBiomes, ivec2(biome, 1), 0).rgb * 1.3;
  if (tint == 1 || tint == 2) c = mix(vec3(dot(c, vec3(0.3, 0.59, 0.11))), c, 0.82);
  bool wall = vNormal.y < 0.5;
  bool painted = vDesign == 1 && vPaint >= 0;
  if (painted) {
    c = texelFetch(uColours, ivec2(vPaint, 0), 0).rgb;
  } else if (depth > 0.0 && !wall) {
    vec3 water = vec3(0.247, 0.463, 0.894) * texelFetch(uBiomes, ivec2(biome, 2), 0).rgb * 1.9;
    c = mix(mix(c, water, 0.62), water * 0.52, (1.0 - exp(-depth * 0.16)) * 0.9);
  }
  // Under the top block a column is earth and stone, whatever grows on it. What the design
  // stands on the ground (a tree, a boulder) is itself all the way down to the ground.
  if (wall && !(painted && above > 0.001)) c = mix(c, vec3(0.42, 0.38, 0.34), 0.6);
  // the sun stands in the north-west, as on the flat map
  float light = wall ? (abs(vNormal.x) > 0.5 ? (vNormal.x < 0.0 ? 0.86 : 0.62) : (vNormal.z < 0.0 ? 0.78 : 0.54)) : 1.0;
  c *= light;
  float alpha = 1.0;
  if (planned && vDesign == 0) {
    if (above > 0.001) c = mix(c, uHot * light, 0.38 + 0.34 * clamp(above / 14.0, 0.0, 1.0));
    else if (!wall && vTop < vTarget) c = mix(c, uCool, 0.45);
  }
  if (uGhost == 1) alpha = 0.5;
  o = vec4(c, alpha);
}`;

function compile(gl: WebGL2RenderingContext, vs: string, fs: string): WebGLProgram {
  const program = gl.createProgram()!;
  for (const [type, src] of [
    [gl.VERTEX_SHADER, vs],
    [gl.FRAGMENT_SHADER, fs],
  ] as const) {
    const shader = gl.createShader(type)!;
    gl.shaderSource(shader, src);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader) ?? "shader");
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program) ?? "link");
  return program;
}

export class Relief {
  private gl: WebGL2RenderingContext;
  private program: WebGLProgram;
  private uniforms = new Map<string, WebGLUniformLocation | null>();
  private cells: WebGLTexture;
  private target: WebGLTexture;
  private palette: WebGLTexture;
  private biomes: WebGLTexture;
  private colours: WebGLTexture;
  private n = 0;
  mode: ReliefMode = "now";
  /** The colours of ground to cut and ground to put back, and of the sky behind it all. */
  hot: [number, number, number] = [0.96, 0.77, 0.26];
  cool: [number, number, number] = [0.42, 0.65, 1];
  sky: [number, number, number] = [0.06, 0.07, 0.08];

  constructor(readonly canvas: HTMLCanvasElement) {
    const gl = canvas.getContext("webgl2", { antialias: true, alpha: false });
    if (!gl) throw new Error("This browser has no WebGL 2.");
    this.gl = gl;
    this.program = compile(gl, VS, FS);
    [this.cells, this.target, this.palette, this.biomes, this.colours] = [this.texture(0), this.texture(1), this.texture(2), this.texture(3), this.texture(4)];
    gl.bindVertexArray(gl.createVertexArray());
  }
  private texture(unit: number): WebGLTexture {
    const gl = this.gl;
    const t = gl.createTexture()!;
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, t);
    for (const p of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, p, gl.NEAREST);
    for (const p of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D, p, gl.CLAMP_TO_EDGE);
    return t;
  }
  private u(name: string): WebGLUniformLocation | null {
    if (!this.uniforms.has(name)) this.uniforms.set(name, this.gl.getUniformLocation(this.program, name));
    return this.uniforms.get(name)!;
  }
  setPalette(rgba: Uint8Array): void {
    const { rows, data } = paletteImage(rgba);
    this.gl.activeTexture(this.gl.TEXTURE2);
    this.gl.texImage2D(this.gl.TEXTURE_2D, 0, this.gl.RGBA, 256, rows, 0, this.gl.RGBA, this.gl.UNSIGNED_BYTE, data);
  }
  setBiomes(biomes: Biome[]): void {
    this.gl.activeTexture(this.gl.TEXTURE3);
    this.gl.texImage2D(this.gl.TEXTURE_2D, 0, this.gl.RGBA, 256, 3, 0, this.gl.RGBA, this.gl.UNSIGNED_BYTE, biomeImage(biomes));
  }
  /** Take in the columns to draw. */
  upload(region: Region): void {
    const gl = this.gl;
    this.n = region.n;
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.activeTexture(gl.TEXTURE0);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16UI, region.n, region.n, 0, gl.RGBA_INTEGER, gl.UNSIGNED_SHORT, region.cells);
    gl.activeTexture(gl.TEXTURE1);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16I, region.n, region.n, 0, gl.RGBA_INTEGER, gl.SHORT, region.target);
    const colours = new Uint8Array(256 * 4);
    colours.set(region.colours.subarray(0, colours.length));
    gl.activeTexture(gl.TEXTURE4);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 256, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, colours);
  }
  /** Draw the uploaded region. `origin` is its corner relative to the point looked at (x, y, z). */
  draw(orbit: Orbit, size: Size, dpr: number, origin: [number, number, number]): Float32Array {
    const gl = this.gl;
    const [w, h] = [Math.max(1, Math.round(size.w * dpr)), Math.max(1, Math.round(size.h * dpr))];
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    const view = viewProjection(orbit, w / h);
    gl.viewport(0, 0, w, h);
    gl.clearColor(this.sky[0], this.sky[1], this.sky[2], 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    if (!this.n) return view;
    gl.useProgram(this.program);
    gl.enable(gl.DEPTH_TEST);
    gl.disable(gl.CULL_FACE);
    gl.uniform1i(this.u("uCells"), 0);
    gl.uniform1i(this.u("uTarget"), 1);
    gl.uniform1i(this.u("uPalette"), 2);
    gl.uniform1i(this.u("uBiomes"), 3);
    gl.uniform1i(this.u("uColours"), 4);
    gl.uniform1i(this.u("uN"), this.n);
    gl.uniform1i(this.u("uMode"), this.mode === "now" ? 0 : this.mode === "left" ? 1 : 2);
    gl.uniformMatrix4fv(this.u("uView"), false, view);
    gl.uniform3f(this.u("uOrigin"), origin[0], origin[1], origin[2]);
    gl.uniform3f(this.u("uHot"), this.hot[0], this.hot[1], this.hot[2]);
    gl.uniform3f(this.u("uCool"), this.cool[0], this.cool[1], this.cool[2]);
    gl.uniform1i(this.u("uGhost"), 0);
    gl.disable(gl.BLEND);
    gl.depthMask(true);
    gl.drawArraysInstanced(gl.TRIANGLES, 0, 18, this.n * this.n);
    if (this.mode === "left") {
      // what still stands above the target, see-through over the ground it will leave
      gl.uniform1i(this.u("uGhost"), 1);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
      gl.depthMask(false);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 18, this.n * this.n);
      gl.depthMask(true);
      gl.disable(gl.BLEND);
    }
    return view;
  }
}
