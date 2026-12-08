import { expect, test } from "bun:test";
import type { Api, TileRef } from "../src/api";
import { TileData, TileStore } from "../src/tiles";

const TILE = 512;
const CELLS = TILE * TILE;
/** A tile file as the server writes it, every column the same. */
function file(block: number, height: number): ArrayBuffer {
  const buf = new ArrayBuffer(16 + CELLS * 7 + 4096);
  const head = new DataView(buf);
  head.setUint32(0, 0x53505431, false);
  head.setUint8(4, 2);
  head.setUint16(6, TILE, true);
  new Uint16Array(buf, 16, CELLS).fill(block);
  new Int16Array(buf, 16 + CELLS * 2, CELLS).fill(height);
  return buf;
}
/** A chunk's columns as a `chunk` event carries them. */
function cells(block: number, height: number): Uint8Array {
  const out = new Uint8Array(256 * 7);
  const view = new DataView(out.buffer);
  for (let i = 0; i < 256; i++) {
    view.setUint16(i * 2, block, true);
    view.setInt16(512 + i * 2, height, true);
  }
  out.fill(3, 1024, 1280);
  return out;
}
const settle = () => new Promise((r) => setTimeout(r, 5));

test("a chunk told as it changes is written into the tile that holds it", () => {
  const data = new TileData(file(1, 64));
  data.setChunk(2, 5, cells(9, -12), 777);
  const at = (5 * 16 + 3) * TILE + 2 * 16 + 4;
  expect([data.block[at], data.height[at], data.depth[at], data.seen[5 * 32 + 2]]).toEqual([9, -12, 3, 777]);
  expect([data.block[at - 16 * 3], data.height[at + TILE * 16]]).toEqual([1, 64]); // its neighbours are as they were
  expect([...data.chunkTexels(2, 5).slice(0, 4)]).toEqual([9, 65536 - 12, 3, 0]);
  // only when it was last seen
  data.setChunk(0, 0, new Uint8Array(0), 5);
  expect([data.block[0], data.seen[0]]).toEqual([1, 5]);
});

test("a tile that took every change is not fetched again, and one that missed a change is", async () => {
  let fetched = 0;
  const repainted: [number, number][] = [];
  const api = { tiles: async () => ({ tiles: [[0, 0, 0, 1]] as TileRef[] }), tile: async () => (fetched++, file(1, 64)) } as unknown as Api;
  const store = new TileStore<number>(api, () => 0, () => {}, () => {}, (_, cx, cz) => repainted.push([cx, cz]));
  const view = { camera: { x: 100, z: 100, scale: 1 }, size: { w: 64, h: 64 } };
  const draw = () => store.visible(view.camera, view.size, 0);
  await store.open("w", "d");
  draw();
  await settle();
  expect([fetched, draw().length]).toEqual([1, 1]);

  // a block changes: the page is told the chunk, then that the tile has a new version
  store.patch(3, 4, 900, cells(7, 70));
  store.update([[0, 0, 0, 2]]);
  draw();
  await settle();
  expect([fetched, repainted]).toEqual([1, [[3, 4]]]);
  expect(store.at(3 * 16 + 1, 4 * 16 + 1)!.tile.data.block[store.at(3 * 16 + 1, 4 * 16 + 1)!.index]).toBe(7);

  // the stream fell behind: nothing is known to be up to date, so the next version is fetched
  store.distrust();
  store.update([[0, 0, 0, 3]]);
  draw();
  await settle();
  expect(fetched).toBe(2);

  // a change told for a tile that isn't here is remembered against it
  store.patch(40, 0, 901, cells(7, 70)); // tile 1, 0
  store.update([[0, 1, 0, 1]]);
  store.visible({ x: 700, z: 100, scale: 1 }, view.size, 0);
  await settle();
  expect(fetched).toBe(3);
});
