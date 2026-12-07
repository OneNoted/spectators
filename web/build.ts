// Bundle the map into web/dist: one script, one stylesheet, one page and its typeface. The server embeds that folder.
import { cp, mkdir, rm } from "node:fs/promises";

const out = new URL("./dist/", import.meta.url).pathname;
await rm(out, { recursive: true, force: true });
await mkdir(out, { recursive: true });
const result = await Bun.build({
  entrypoints: [new URL("./src/main.ts", import.meta.url).pathname],
  outdir: out,
  target: "browser",
  minify: true,
  sourcemap: "none",
  naming: "map.js",
});
if (!result.success) {
  for (const log of result.logs) console.error(log);
  process.exit(1);
}
await cp(new URL("./src/index.html", import.meta.url).pathname, out + "index.html");
await cp(new URL("./src/style.css", import.meta.url).pathname, out + "map.css");
// Inter, under the SIL Open Font License (src/fonts/LICENSE)
await cp(new URL("./src/fonts/inter-latin-wght-normal.woff2", import.meta.url).pathname, out + "inter.woff2");
console.log(`built ${result.outputs.map((o) => `${o.path.split("/").pop()} (${(o.size / 1024).toFixed(1)} KiB)`).join(", ")}`);
