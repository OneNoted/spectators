// The WebGL2 renderer. Tiles carry data (block, height, water depth, biome, light), not pixels: the
// colours, relief shading and layers are all decided here, so switching a layer costs nothing.

import type { Biome } from "./api";
import { TILE, type Camera, type Size } from "./camera";
import type { Loaded, TileData } from "./tiles";

export type Layer = "terrain" | "height" | "biomes" | "age" | "light";
const LAYERS: Layer[] = ["terrain", "height", "biomes", "age", "light"];

export interface GpuTile {
  tex: WebGLTexture;
  seen: WebGLTexture;
}

const QUAD_VS = `#version 300 es
uniform vec4 uRect; // x, y, w, h in clip space
out vec2 vUv;
void main() {
  vec2 p = vec2(gl_VertexID & 1, gl_VertexID >> 1);
  vUv = p;
  gl_Position = vec4(uRect.xy + p * uRect.zw, 0.0, 1.0);
}`;

// Land nobody has seen yet: a dark sheet with a faint chunk grid, like an unfilled map.
const PAPER_FS = `#version 300 es
precision highp float;
uniform vec2 uCenter;  // world block at the screen centre, wrapped to keep precision
uniform vec2 uSize;    // device pixels
uniform float uScale;  // device pixels per block
out vec4 o;
float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float grid(vec2 w, float step, float px) {
  vec2 g = abs(fract(w / step - 0.5) - 0.5) * step * uScale;
  return 1.0 - smoothstep(0.0, px, min(g.x, g.y));
}
void main() {
  vec2 px = gl_FragCoord.xy - uSize * 0.5;
  vec2 w = uCenter + vec2(px.x, -px.y) / uScale;
  vec3 paper = vec3(0.059, 0.067, 0.078);
  // grain: fixed to the screen so it doesn't shimmer when panning
  float grain = hash(floor(gl_FragCoord.xy * 0.5)) - 0.5;
  paper += grain * 0.008;
  float chunk = grid(w, 16.0, 1.0) * smoothstep(1.5, 5.0, uScale);
  float region = grid(w, 512.0, 1.2) * smoothstep(0.02, 0.08, uScale);
  float far = grid(w, 8192.0, 1.4);
  vec3 ink = vec3(0.20, 0.22, 0.25);
  paper = mix(paper, ink, clamp(chunk * 0.30 + region * 0.45 + far * 0.5, 0.0, 0.6));
  o = vec4(paper, 1.0);
}`;

const TILE_FS = `#version 300 es
precision highp float;
precision highp usampler2D;
uniform usampler2D uTile;
uniform usampler2D uSeen;
uniform sampler2D uPalette;
uniform sampler2D uBiomes;
uniform int uLayer;
uniform float uNow;       // seconds, relative to uEpoch
uniform uint uEpoch;
uniform float uTexel;     // blocks per texel
uniform vec2 uHeights;    // min_y, height of the dimension
uniform float uRelief;
in vec2 vUv;
out vec4 o;

int heightAt(ivec2 p) {
  uint h = texelFetch(uTile, clamp(p, ivec2(0), ivec2(${TILE - 1})), 0).g;
  return int(h) - (h > 32767u ? 65536 : 0);
}
bool known(ivec2 p) { return texelFetch(uTile, clamp(p, ivec2(0), ivec2(${TILE - 1})), 0).r != 65535u; }
vec3 ramp(float t, vec3 a, vec3 b, vec3 c, vec3 d) {
  t = clamp(t, 0.0, 1.0) * 3.0;
  return t < 1.0 ? mix(a, b, t) : t < 2.0 ? mix(b, c, t - 1.0) : mix(c, d, t - 2.0);
}
void main() {
  // A pixel centre that lands exactly on the tile's far edge would read past the texture, and that
  // reads as the void: a dark line one pixel wide along the edge.
  ivec2 p = min(ivec2(vUv * float(${TILE})), ivec2(${TILE - 1}));
  uvec4 t = texelFetch(uTile, p, 0);
  if (t.r == 65535u) discard;
  int h = int(t.g) - (t.g > 32767u ? 65536 : 0);
  float depth = float(t.b);
  int biome = int(t.a & 255u);
  uint light = t.a >> 8;

  vec4 pal = texelFetch(uPalette, ivec2(int(t.r & 255u), int(t.r >> 8)), 0);
  int tint = int(pal.a * 255.0 + 0.5);
  vec3 c = pal.rgb;
  if (tint == 1) c *= texelFetch(uBiomes, ivec2(biome, 0), 0).rgb * 1.32;
  if (tint == 2) c *= texelFetch(uBiomes, ivec2(biome, 1), 0).rgb * 1.3;
  if (tint == 1 || tint == 2) c = mix(vec3(dot(c, vec3(0.3, 0.59, 0.11))), c, 0.82);
  if (t.r == 0u && depth == 0.0) c = vec3(0.05, 0.05, 0.08); // the void

  // relief: light from the north-west, from the slope towards the west and north neighbours
  float west = known(p + ivec2(-1, 0)) ? float(h - heightAt(p + ivec2(-1, 0))) : 0.0;
  float north = known(p + ivec2(0, -1)) ? float(h - heightAt(p + ivec2(0, -1))) : 0.0;
  float slope = clamp((west + north) / max(uTexel, 1.0), -4.0, 4.0);
  float shade = 1.0 + uRelief * (slope > 0.0 ? 0.075 : 0.11) * slope;
  float tone = 0.94 + 0.12 * clamp((float(h) - uHeights.x) / uHeights.y, 0.0, 1.0);

  if (depth > 0.0) {
    vec3 water = vec3(0.247, 0.463, 0.894) * texelFetch(uBiomes, ivec2(biome, 2), 0).rgb * 1.9;
    float deep = 1.0 - exp(-depth * 0.16);
    c = mix(mix(c * shade, water, 0.62), water * 0.52, deep * 0.9);
  } else {
    c *= shade * tone;
  }

  if (uLayer == 1) {
    float e = (float(h) - uHeights.x) / uHeights.y;
    vec3 hyp = ramp(e * 1.6 - 0.12, vec3(0.16, 0.30, 0.25), vec3(0.50, 0.62, 0.36), vec3(0.86, 0.78, 0.50), vec3(0.98, 0.96, 0.92));
    if (depth > 0.0) hyp = mix(vec3(0.35, 0.55, 0.78), vec3(0.08, 0.16, 0.36), 1.0 - exp(-depth * 0.1));
    float line = (h % 16 == 0 && depth == 0.0 && (west != 0.0 || north != 0.0)) ? 0.82 : 1.0;
    c = hyp * (1.0 + (shade - 1.0) * 1.4) * line;
  } else if (uLayer == 2) {
    float f = float(biome);
    vec3 b = 0.5 + 0.5 * cos(6.2831 * (f * 0.6180339 + vec3(0.0, 0.33, 0.67)));
    vec3 g = texelFetch(uBiomes, ivec2(biome, 0), 0).rgb;
    c = mix(mix(g, b, 0.45), c, 0.25) * (0.9 + 0.1 * shade);
  } else if (uLayer == 3) {
    uint seen = texelFetch(uSeen, p / 16, 0).r;
    float days = seen == 0u ? 400.0 : max(0.0, uNow - float(int(seen - uEpoch))) / 86400.0;
    float t01 = clamp(log2(1.0 + days) / 8.0, 0.0, 1.0);
    vec3 heat = ramp(t01, vec3(0.20, 0.66, 0.42), vec3(0.86, 0.80, 0.30), vec3(0.83, 0.45, 0.22), vec3(0.42, 0.30, 0.34));
    float grey = dot(c, vec3(0.3, 0.59, 0.11));
    c = mix(vec3(grey), heat, 0.72) * (0.75 + 0.5 * grey);
  } else if (uLayer == 4) {
    // The land by night: lamplight where there is block light, and red where a monster can
    // spawn: full red where no sky reaches (day and night), a wash of it under open sky (night).
    float lamp = float(light & 15u) / 15.0;
    float sky = float((light >> 4) & 7u);
    float grey = dot(c, vec3(0.3, 0.59, 0.11));
    vec3 night = vec3(0.07, 0.09, 0.16) + grey * vec3(0.30, 0.33, 0.42);
    vec3 glow = ramp(lamp, vec3(0.42, 0.20, 0.10), vec3(0.86, 0.50, 0.16), vec3(1.0, 0.80, 0.36), vec3(1.0, 0.96, 0.74));
    c = lamp > 0.0 ? mix(night, glow * (0.62 + 0.55 * grey), 0.3 + 0.6 * lamp) : night;
    if ((light & 128u) != 0u && lamp == 0.0) c = mix(c, vec3(0.86, 0.13, 0.11), sky == 0.0 ? 0.88 : 0.42);
  }
  // an inked shoreline where the drawing meets land nobody has seen
  if (!known(p + ivec2(1, 0)) || !known(p + ivec2(-1, 0)) || !known(p + ivec2(0, 1)) || !known(p + ivec2(0, -1))) c = mix(c, vec3(0.059, 0.067, 0.078), 0.6);
  o = vec4(c, 1.0);
}`;

/** The block colours as a texture 256 wide: RGBA per block state; alpha carries the tint (0 none, 1 grass, 2 foliage, 3 water). */
export function paletteImage(rgba: Uint8Array): { rows: number; data: Uint8Array } {
  const rows = Math.max(1, Math.ceil(rgba.length / 4 / 256));
  const data = new Uint8Array(rows * 256 * 4);
  data.set(rgba.subarray(0, data.length));
  return { rows, data };
}
/** The biome colours as a 256 by 3 texture: row 0 grass, row 1 foliage, row 2 water, one column per biome id. */
export function biomeImage(biomes: Biome[]): Uint8Array {
  const data = new Uint8Array(256 * 3 * 4);
  const fallback: [string, string, string] = ["#79c05a", "#59ae30", "#3f76e4"];
  for (let i = 0; i < 256; i++) {
    const b = biomes[i];
    [b?.grass ?? fallback[0], b?.foliage ?? fallback[1], b?.water ?? fallback[2]].forEach((colour, row) => {
      let [r, g, bl] = hex(colour);
      // water is stored relative to the default water colour, so default water stays as painted
      if (row === 2) [r, g, bl] = [Math.min(255, (r / 0x3f) * 134), Math.min(255, (g / 0x76) * 134), Math.min(255, (bl / 0xe4) * 134)];
      data.set([r, g, bl, 255], (row * 256 + i) * 4);
    });
  }
  return data;
}

function compile(gl: WebGL2RenderingContext, vs: string, fs: string): WebGLProgram {
  const program = gl.createProgram()!;
  for (const [type, src] of [
    [gl.VERTEX_SHADER, vs],
    [gl.FRAGMENT_SHADER, fs],
  ] as const) {
    const s = gl.createShader(type)!;
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s) ?? "shader failed to compile");
    gl.attachShader(program, s);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program) ?? "shader failed to link");
  return program;
}

const hex = (s: string): [number, number, number] => {
  const n = parseInt(s.replace("#", ""), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
};

export class Renderer {
  private gl: WebGL2RenderingContext;
  private paper: WebGLProgram;
  private tile: WebGLProgram;
  private uniforms = new Map<string, WebGLUniformLocation | null>();
  private palette: WebGLTexture;
  private biomes: WebGLTexture;
  /** `seen` times are sent relative to this, so they keep full precision as floats. */
  private epoch = Math.floor(Date.now() / 1000) - 86400 * 365;
  layer: Layer = "terrain";
  relief = 1;
  heights: [number, number] = [-64, 384];

  constructor(readonly canvas: HTMLCanvasElement) {
    const gl = canvas.getContext("webgl2", { antialias: false, alpha: false });
    if (!gl) throw new Error("This map needs WebGL 2, which this browser doesn't provide.");
    this.gl = gl;
    this.paper = compile(gl, QUAD_VS, PAPER_FS);
    this.tile = compile(gl, QUAD_VS, TILE_FS);
    gl.bindVertexArray(gl.createVertexArray());
    this.palette = this.texture();
    this.biomes = this.texture();
    this.setPalette(new Uint8Array([128, 128, 128, 0]));
    this.setBiomes([]);
  }

  private texture(): WebGLTexture {
    const gl = this.gl;
    const t = gl.createTexture()!;
    gl.bindTexture(gl.TEXTURE_2D, t);
    for (const p of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, p, gl.NEAREST);
    for (const p of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D, p, gl.CLAMP_TO_EDGE);
    return t;
  }
  private u(program: WebGLProgram, name: string): WebGLUniformLocation | null {
    const k = (program === this.tile ? "t." : "p.") + name;
    if (!this.uniforms.has(k)) this.uniforms.set(k, this.gl.getUniformLocation(program, name));
    return this.uniforms.get(k)!;
  }

  setPalette(rgba: Uint8Array): void {
    const gl = this.gl;
    const { rows, data } = paletteImage(rgba);
    gl.bindTexture(gl.TEXTURE_2D, this.palette);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 256, rows, 0, gl.RGBA, gl.UNSIGNED_BYTE, data);
  }
  setBiomes(biomes: Biome[]): void {
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.biomes);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 256, 3, 0, gl.RGBA, gl.UNSIGNED_BYTE, biomeImage(biomes));
  }

  upload = (data: TileData): GpuTile => {
    const gl = this.gl;
    const tex = this.texture();
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16UI, TILE, TILE, 0, gl.RGBA_INTEGER, gl.UNSIGNED_SHORT, data.texels());
    const seen = this.texture();
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.R32UI, 32, 32, 0, gl.RED_INTEGER, gl.UNSIGNED_INT, data.seen);
    return { tex, seen };
  };
  /** One chunk of a tile changed: 256 texels of it, and when it was last seen. */
  patch = (t: Loaded<GpuTile>, cx: number, cz: number): void => {
    const gl = this.gl;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, t.gpu.tex);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, cx * 16, cz * 16, 16, 16, gl.RGBA_INTEGER, gl.UNSIGNED_SHORT, t.data.chunkTexels(cx, cz));
    gl.bindTexture(gl.TEXTURE_2D, t.gpu.seen);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, cx, cz, 1, 1, gl.RED_INTEGER, gl.UNSIGNED_INT, t.data.seen.subarray(cz * 32 + cx, cz * 32 + cx + 1));
  };
  release = (t: GpuTile): void => {
    this.gl.deleteTexture(t.tex);
    this.gl.deleteTexture(t.seen);
  };

  resize(size: Size, dpr: number): void {
    const [w, h] = [Math.max(1, Math.round(size.w * dpr)), Math.max(1, Math.round(size.h * dpr))];
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
  }

  draw(camera: Camera, size: Size, tiles: Loaded<GpuTile>[]): void {
    const gl = this.gl;
    const [w, h] = [this.canvas.width, this.canvas.height];
    const dpr = w / size.w;
    gl.viewport(0, 0, w, h);
    gl.disable(gl.BLEND);

    gl.useProgram(this.paper);
    gl.uniform4f(this.u(this.paper, "uRect"), -1, -1, 2, 2);
    // wrapped to the coarsest grid so the shader's floats stay exact far from the origin
    gl.uniform2f(this.u(this.paper, "uCenter"), ((camera.x % 8192) + 8192) % 8192, ((camera.z % 8192) + 8192) % 8192);
    gl.uniform2f(this.u(this.paper, "uSize"), w, h);
    gl.uniform1f(this.u(this.paper, "uScale"), camera.scale * dpr);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);

    gl.useProgram(this.tile);
    gl.uniform1i(this.u(this.tile, "uTile"), 0);
    gl.uniform1i(this.u(this.tile, "uSeen"), 1);
    gl.uniform1i(this.u(this.tile, "uPalette"), 2);
    gl.uniform1i(this.u(this.tile, "uBiomes"), 3);
    gl.uniform1i(this.u(this.tile, "uLayer"), LAYERS.indexOf(this.layer));
    gl.uniform1f(this.u(this.tile, "uNow"), Date.now() / 1000 - this.epoch);
    gl.uniform1ui(this.u(this.tile, "uEpoch"), this.epoch);
    gl.uniform2f(this.u(this.tile, "uHeights"), this.heights[0], this.heights[1]);
    gl.uniform1f(this.u(this.tile, "uRelief"), this.relief);
    gl.activeTexture(gl.TEXTURE2);
    gl.bindTexture(gl.TEXTURE_2D, this.palette);
    gl.activeTexture(gl.TEXTURE3);
    gl.bindTexture(gl.TEXTURE_2D, this.biomes);
    for (const t of tiles) {
      const span = TILE * 2 ** t.level;
      // positions are worked out in doubles here; the shader only sees clip space
      const x0 = ((t.x * span - camera.x) * camera.scale * 2) / size.w;
      const y0 = ((t.z * span - camera.z) * camera.scale * 2) / size.h;
      const [sw, sh] = [(span * camera.scale * 2) / size.w, (span * camera.scale * 2) / size.h];
      gl.uniform4f(this.u(this.tile, "uRect"), x0, -y0, sw, -sh);
      gl.uniform1f(this.u(this.tile, "uTexel"), 2 ** t.level);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, t.gpu.tex);
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, t.gpu.seen);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }
  }
}
