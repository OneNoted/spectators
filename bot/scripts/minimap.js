// Minimap / topology toolkit built from the bot's loaded world. No native deps (tiny PNG encoder over zlib).
//   M.render({ center, radius=48, scale=4, mode, name, markers }) -> { file, ... }
//     modes: terrain | height | slope | light | ores
//     overlays: chunk grid + coordinate labels, scale bar, legend, bot/players/hostiles/animals/torches/farm/markers
//   M.scan(center, radius) -> cached grid { N, x0, z0, top[], name[] }   (top = surface y, name = surface block)
//   M.heightAt(x, z), M.findFlat({ size, maxSpread, center, radius, avoidBuilt }) -> ranked sites
//   M.summary({ center, radius }) -> text: height range, biomes of blocks, water, builds, mobs
//   globalThis.mapMarkers = [{ x, z, label, color:[r,g,b] }]  (drawn on every map)
const fs = require('fs')
const path = require('path')
const zlib = require('zlib')
/** Install M to scan loaded columns, find flat sites, compute block light and render a PNG under shots/. Coordinates are world block positions. */
module.exports = (bot, mcData) => {
  const { Vec3 } = require('vec3')
  const OUT = path.join(__dirname, '..', 'shots')
  fs.mkdirSync(OUT, { recursive: true })

  // ---------- PNG ----------
  const crcT = (() => {
    const t = new Uint32Array(256)
    for (let n = 0; n < 256; n++) {
      let c = n
      for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1
      t[n] = c >>> 0
    }
    return t
  })()
  const crc = (buf) => {
    let c = 0xffffffff
    for (const b of buf) c = crcT[(c ^ b) & 0xff] ^ (c >>> 8)
    return (c ^ 0xffffffff) >>> 0
  }
  function png(w, h, rgba) {
    const chunk = (type, data) => {
      const len = Buffer.alloc(4)
      len.writeUInt32BE(data.length)
      const td = Buffer.concat([Buffer.from(type), data])
      const c = Buffer.alloc(4)
      c.writeUInt32BE(crc(td))
      return Buffer.concat([len, td, c])
    }
    const ihdr = Buffer.alloc(13)
    ihdr.writeUInt32BE(w, 0)
    ihdr.writeUInt32BE(h, 4)
    ihdr[8] = 8
    ihdr[9] = 6
    const raw = Buffer.alloc((w * 4 + 1) * h)
    for (let y = 0; y < h; y++) rgba.copy(raw, y * (w * 4 + 1) + 1, y * w * 4, (y + 1) * w * 4)
    return Buffer.concat([
      Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
      chunk('IHDR', ihdr),
      chunk('IDAT', zlib.deflateSync(raw)),
      chunk('IEND', Buffer.alloc(0))
    ])
  }
  // ---------- canvas helpers ----------
  function canvas(W, H) {
    const img = Buffer.alloc(W * H * 4)
    const set = (x, y, c, a = 1) => {
      if (x < 0 || y < 0 || x >= W || y >= H) return
      const o = (y * W + x) * 4
      img[o] = Math.round(img[o] * (1 - a) + c[0] * a)
      img[o + 1] = Math.round(img[o + 1] * (1 - a) + c[1] * a)
      img[o + 2] = Math.round(img[o + 2] * (1 - a) + c[2] * a)
      img[o + 3] = 255
    }
    const rect = (x, y, w, h, c, a = 1) => {
      for (let i = 0; i < w; i++) for (let j = 0; j < h; j++) set(x + i, y + j, c, a)
    }
    const disc = (cx, cy, r, c) => {
      for (let i = -r; i <= r; i++)
        for (let j = -r; j <= r; j++) if (i * i + j * j <= r * r) set(cx + i, cy + j, c)
    }
    // 3x5 bitmap font (digits, minus, letters used in labels)
    const F = {
      0: '111101101101111',
      1: '010110010010111',
      2: '111001111100111',
      3: '111001111001111',
      4: '101101111001001',
      5: '111100111001111',
      6: '111100111101111',
      7: '111001001001001',
      8: '111101111101111',
      9: '111101111001111',
      '-': '000000111000000',
      ' ': '000000000000000',
      x: '000101010101000',
      z: '000111010100111',
      m: '000111111101101',
      y: '101101111001111',
      N: '101111111111101',
      '=': '000111000111000',
      '.': '000000000000010',
      ':': '000010000010000',
      a: '000110011101111',
      b: '100100111101111',
      c: '000111100100111',
      d: '001001111101111',
      e: '000111111100111',
      f: '011100110100100',
      g: '111101111001111',
      h: '100100111101101',
      i: '010000010010010',
      k: '100101110101101',
      l: '110010010010111',
      n: '000110101101101',
      o: '000111101101111',
      p: '000111101111100',
      r: '000111100100100',
      s: '000111100001111',
      t: '010111010010011',
      u: '000101101101111',
      v: '000101101101010',
      w: '000101101111111'
    }
    const text = (x, y, str, c = [255, 255, 255], s = 2, bg = [0, 0, 0]) => {
      const w = String(str).length * 4 * s
      rect(x - 1, y - 1, w + 1, 5 * s + 2, bg, 0.55)
      let cx = x
      for (const ch of String(str)) {
        const g = F[ch] || F[' ']
        for (let r = 0; r < 5; r++)
          for (let q = 0; q < 3; q++) if (g[r * 3 + q] === '1') rect(cx + q * s, y + r * s, s, s, c)
        cx += 4 * s
      }
    }
    return { img, set, rect, disc, text, W, H }
  }
  // ---------- world scan (cached) ----------
  const SKIP =
    /^(air|cave_air|void_air|short_grass|tall_grass|fern|large_fern|vine|torch|wall_torch|lantern|snow|dead_bush|bush)$/
  const PALETTE = [
    [/water|bubble|kelp|seagrass/, [52, 92, 196]],
    [/lava/, [230, 100, 20]],
    [/grass_block|moss/, [96, 158, 66]],
    [/farmland/, [110, 76, 46]],
    [/wheat|carrots|potatoes|beetroots|_stem/, [205, 192, 72]],
    [/^melon$|^pumpkin$/, [120, 170, 40]],
    [/leaves/, [48, 110, 40]],
    [/_log|_wood/, [104, 80, 50]],
    [/planks|stairs|slab|fence|door|trapdoor|chest|crafting|barrel|bookshelf/, [176, 134, 82]],
    [/cobble|stone_brick|bricks/, [118, 118, 118]],
    [/sand|sandstone/, [218, 206, 150]],
    [/gravel/, [140, 134, 128]],
    [/snow|ice/, [236, 240, 245]],
    [/dirt|podzol|mud|path/, [130, 96, 64]],
    [/obsidian|portal/, [60, 25, 95]],
    [/glass/, [200, 230, 240]],
    [/flower|poppy|dandelion|tulip|rose|orchid|allium|bluet|daisy|lily|peony|lilac/, [220, 90, 120]],
    [/stone|andesite|diorite|granite|tuff|deepslate|calcite/, [125, 125, 125]],
    [/wool|carpet|terracotta|concrete/, [180, 120, 160]],
    [/hay/, [210, 180, 60]]
  ]
  const colorOf = (n) => {
    for (const [re, c] of PALETTE) if (re.test(n)) return c
    return [150, 150, 150]
  }
  const BUILT =
    /planks|fence|wall|glass|door|stairs|slab|cobblestone|brick|torch|lantern|chest|bed|portal|crafting|furnace|hay|carpet|wool|barrel|bookshelf|concrete|terracotta/
  let cache = null
  function scan(center = bot.entity.position.floored(), radius = 48) {
    const N = radius * 2 + 1
    const x0 = center.x - radius
    const z0 = center.z - radius
    if (cache && cache.x0 === x0 && cache.z0 === z0 && cache.N === N && Date.now() - cache.t < 4000) return cache
    const top = new Int32Array(N * N).fill(-9999)
    const name = new Array(N * N).fill(null)
    const blocks = new Array(N * N).fill(null)
    for (let i = 0; i < N; i++) {
      for (let j = 0; j < N; j++) {
        const x = x0 + i
        const z = z0 + j
        for (let y = center.y + 40; y > center.y - 48; y--) {
          const b = bot.blockAt(new Vec3(x, y, z))
          if (!b) continue
          if (
            SKIP.test(b.name) ||
            (b.boundingBox === 'empty' &&
              !/water|lava|wheat|_stem|flower|poppy|dandelion|tulip|carrots|potatoes/.test(b.name))
          )
            continue
          top[j * N + i] = y
          name[j * N + i] = b.name
          blocks[j * N + i] = b
          break
        }
      }
    }
    cache = { N, x0, z0, top, name, blocks, center, radius, t: Date.now() }
    return cache
  }
  const at = (g, x, z) => {
    const i = x - g.x0
    const j = z - g.z0
    return i < 0 || j < 0 || i >= g.N || j >= g.N ? -1 : j * g.N + i
  }
  function heightAt(x, z) {
    const g = scan()
    const k = at(g, x, z)
    return k < 0 ? null : g.top[k]
  }
  // ---------- analyses ----------
  function findFlat({
    size = 9,
    maxSpread = 0,
    center = bot.entity.position.floored(),
    radius = 48,
    avoidBuilt = 4,
    limit = 5,
    ground = /grass_block|dirt|sand|podzol/
  } = {}) {
    const g = scan(center, radius)
    const out = []
    for (let i = 0; i + size <= g.N; i++) {
      for (let j = 0; j + size <= g.N; j++) {
        let lo = 1e9
        let hi = -1e9
        let ok = true
        let water = 0
        for (let a = 0; a < size && ok; a++)
          for (let b = 0; b < size && ok; b++) {
            const k = (j + b) * g.N + (i + a)
            const y = g.top[k]
            const n = g.name[k]
            if (y === -9999 || !n) {
              ok = false
              break
            }
            if (/water/.test(n)) water++
            else if (!ground.test(n)) {
              ok = false
              break
            }
            lo = Math.min(lo, y)
            hi = Math.max(hi, y)
          }
        if (!ok || hi - lo > maxSpread || water) continue
        // open sky (2 above) + no builds nearby
        const X = g.x0 + i
        const Z = g.z0 + j
        let built = false
        for (let a = -avoidBuilt; a < size + avoidBuilt && !built; a += 2)
          for (let b = -avoidBuilt; b < size + avoidBuilt && !built; b += 2)
            for (let dy = -2; dy <= 4; dy++)
              if (BUILT.test(bot.blockAt(new Vec3(X + a, lo + dy, Z + b))?.name || '')) {
                built = true
                break
              }
        if (built) continue
        const d = Math.hypot(X + size / 2 - center.x, Z + size / 2 - center.z)
        out.push({ x0: X, z0: Z, G: hi, spread: hi - lo, dist: Math.round(d) })
      }
    }
    out.sort((a, b) => a.spread - b.spread || a.dist - b.dist)
    // de-overlap
    const picks = []
    for (const s of out) {
      if (picks.every((p) => Math.abs(p.x0 - s.x0) >= size || Math.abs(p.z0 - s.z0) >= size)) picks.push(s)
      if (picks.length >= limit) break
    }
    return picks
  }
  function summary({ center = bot.entity.position.floored(), radius = 48 } = {}) {
    const g = scan(center, radius)
    const counts = {}
    let lo = 1e9
    let hi = -1e9
    let water = 0
    let built = 0
    for (let k = 0; k < g.N * g.N; k++) {
      const n = g.name[k]
      if (!n) continue
      counts[n] = (counts[n] || 0) + 1
      lo = Math.min(lo, g.top[k])
      hi = Math.max(hi, g.top[k])
      if (/water/.test(n)) water++
      if (BUILT.test(n)) built++
    }
    const topBlocks = Object.entries(counts)
      .sort((a, b) => b[1] - a[1])
      .slice(0, 8)
      .map(([n, c]) => `${n} ${Math.round((100 * c) / (g.N * g.N))}%`)
    const ents = {}
    for (const e of Object.values(bot.entities))
      if (
        e !== bot.entity &&
        Math.abs(e.position.x - center.x) <= radius &&
        Math.abs(e.position.z - center.z) <= radius
      )
        ents[e.name || e.username] = (ents[e.name || e.username] || 0) + 1
    return `area ${g.N}x${g.N} around ${center} | surface y ${lo}..${hi} | water ${Math.round((100 * water) / (g.N * g.N))}% | built-top ${built} cols | top blocks: ${topBlocks.join(', ')} | entities: ${JSON.stringify(ents)}`
  }
  // ---------- computed block light (BFS from emitters; 26.3 light packets aren't applied by the bot) ----------
  const EMIT = {
    torch: 14,
    wall_torch: 14,
    lantern: 15,
    glowstone: 15,
    jack_o_lantern: 15,
    sea_lantern: 15,
    campfire: 15,
    lava: 15,
    soul_torch: 10,
    soul_wall_torch: 10,
    soul_lantern: 10,
    shroomlight: 15,
    redstone_torch: 7,
    redstone_wall_torch: 7,
    end_rod: 14,
    ochre_froglight: 15,
    verdant_froglight: 15,
    pearlescent_froglight: 15,
    beacon: 15,
    copper_torch: 14,
    copper_wall_torch: 14
  }
  const passes = (b) =>
    !b || b.boundingBox !== 'block' || /leaves|glass|ice|slab|stairs|fence|wall|farmland|pane|bars/.test(b.name)
  function computeLight(center, radius) {
    const ids = Object.keys(EMIT)
      .filter((n) => mcData.blocksByName[n])
      .map((n) => mcData.blocksByName[n].id)
    const map = new Map()
    const q = []
    const k = (p) => p.x + ',' + p.y + ',' + p.z
    // findBlocks misses blocks far from its search point, so gather sources from a grid of points (surface + cave depth)
    const srcs = new Map()
    for (let dx = -radius - 16; dx <= radius + 16; dx += 24)
      for (let dz = -radius - 16; dz <= radius + 16; dz += 24)
        for (const dy of [0, -24, -48, -72]) {
          for (const p of bot.findBlocks({
            matching: ids,
            maxDistance: 26,
            count: 4000,
            point: center.offset(dx, dy, dz)
          }))
            srcs.set(k(p), p)
        }
    for (const p of srcs.values()) {
      const l = EMIT[bot.blockAt(p).name] || 14
      map.set(k(p), l)
      q.push([p, l])
    }
    const N6 = [
      [1, 0, 0],
      [-1, 0, 0],
      [0, 1, 0],
      [0, -1, 0],
      [0, 0, 1],
      [0, 0, -1]
    ]
    for (let h = 0; h < q.length; h++) {
      const [p, l] = q[h]
      if (l <= 1) continue
      for (const [a, b, c] of N6) {
        const n = p.offset(a, b, c)
        const kk = k(n)
        if ((map.get(kk) || 0) >= l - 1) continue
        if (!passes(bot.blockAt(n))) continue
        map.set(kk, l - 1)
        q.push([n, l - 1])
      }
    }
    return (p) => map.get(k(p)) || 0
  }
  // ---------- render ----------
  const ORE = {
    diamond: [80, 230, 230],
    emerald: [40, 220, 90],
    gold: [250, 210, 40],
    iron: [220, 170, 140],
    lapis: [40, 80, 220],
    redstone: [230, 30, 30],
    coal: [30, 30, 30],
    copper: [210, 120, 70]
  }
  function render({
    center = bot.entity.position.floored(),
    radius = 48,
    scale = 4,
    mode = 'terrain',
    name,
    markers = []
  } = {}) {
    const g = scan(center, radius)
    const MAP = g.N * scale
    const PAD = 16
    const LEG = 18
    const cv = canvas(MAP + PAD, MAP + PAD + LEG)
    const { set, rect, disc, text } = cv
    rect(0, 0, cv.W, cv.H, [20, 22, 26])
    const torchId = mcData.blocksByName.torch.id
    let lo = 1e9
    let hi = -1e9
    for (const y of g.top)
      if (y !== -9999) {
        lo = Math.min(lo, y)
        hi = Math.max(hi, y)
      }
    let dark = 0
    const oreHits = {}
    const lightFn = mode === 'light' ? computeLight(center, radius) : null
    for (let i = 0; i < g.N; i++) {
      for (let j = 0; j < g.N; j++) {
        const k = j * g.N + i
        const y = g.top[k]
        const n = g.name[k]
        let rgb = [0, 0, 0]
        if (n) {
          const yn = i > 0 && j > 0 ? g.top[(j - 1) * g.N + (i - 1)] : y
          const shade = Math.max(0.6, Math.min(1.35, 1 + (yn === -9999 ? 0 : y - yn) * 0.12))
          if (mode === 'height') {
            const t = hi > lo ? (y - lo) / (hi - lo) : 0.5
            rgb = [
              Math.round(40 + 200 * t),
              Math.round(90 + 120 * (1 - Math.abs(t - 0.5) * 2)),
              Math.round(220 - 190 * t)
            ]
            if (/water/.test(n)) rgb = [52, 92, 196]
            if (y % 4 === 0 && i < g.N - 1 && g.top[k + 1] !== y) rgb = rgb.map((v) => v * 0.55) // contour lines
          } else if (mode === 'slope') {
            let s = 0
            for (const [a, b] of [
              [1, 0],
              [-1, 0],
              [0, 1],
              [0, -1]
            ]) {
              const kk = at(g, g.x0 + i + a, g.z0 + j + b)
              if (kk >= 0 && g.top[kk] !== -9999) s = Math.max(s, Math.abs(g.top[kk] - y))
            }
            rgb = s === 0 ? [70, 170, 80] : s === 1 ? [220, 200, 70] : [200, 60, 50]
            if (/water/.test(n)) rgb = [52, 92, 196]
          } else {
            rgb = colorOf(n).map((v) => Math.max(0, Math.min(255, Math.round(v * shade))))
          }
          const b = g.blocks[k]
          if (mode === 'light') {
            const above = new Vec3(b.position.x, y + 1, b.position.z)
            const spawnable =
              b.boundingBox === 'block' &&
              !/leaves|glass|farmland|slab|stairs|fence|water|lava|ice/.test(n) &&
              bot.blockAt(above)?.boundingBox === 'empty' &&
              bot.blockAt(above.offset(0, 1, 0))?.boundingBox === 'empty'
            const bl = lightFn(above)
            if (spawnable && bl === 0) {
              rgb = [215, 35, 35]
              dark++
            } else if (spawnable) {
              const t = Math.min(1, bl / 14)
              rgb = rgb.map((v, c) => Math.round(v * (1 - t * 0.55) + [255, 228, 120][c] * t * 0.55))
            }
          }
          if (mode === 'ores') {
            rgb = rgb.map((v) => Math.round(v * 0.45)) // dim the surface
            for (let yy = y - 1; yy > Math.max(-64, y - 90); yy--) {
              const ob = bot.blockAt(new Vec3(g.x0 + i, yy, g.z0 + j))
              if (!ob) continue
              const m = ob.name.match(/(diamond|emerald|gold|iron|lapis|redstone|coal|copper)_ore/)
              if (m) {
                const o = m[1]
                if ((o !== 'coal' && o !== 'copper') || rgb[0] < 40) {
                  rgb = ORE[o]
                  oreHits[o] = (oreHits[o] || 0) + 1
                  if (['diamond', 'emerald', 'gold', 'lapis'].includes(o)) break
                }
              }
            }
          }
          if (bot.blockAt(new Vec3(b.position.x, y + 1, b.position.z))?.type === torchId) rgb = [255, 232, 60]
        }
        rect(PAD + i * scale, PAD + j * scale, scale, scale, rgb)
      }
    }
    const px = (wx) => PAD + Math.round((wx - g.x0) * scale)
    const pz = (wz) => PAD + Math.round((wz - g.z0) * scale)
    // chunk grid + labels
    for (let x = Math.ceil(g.x0 / 16) * 16; x < g.x0 + g.N; x += 16) {
      for (let y = PAD; y < PAD + MAP; y++) set(px(x), y, [255, 255, 255], 0.22)
      text(px(x) + 2, 2, String(x), [220, 220, 220], 2)
    }
    for (let z = Math.ceil(g.z0 / 16) * 16; z < g.z0 + g.N; z += 16) {
      for (let x = PAD; x < PAD + MAP; x++) set(x, pz(z), [255, 255, 255], 0.22)
      text(1, pz(z) + 2, String(z), [220, 220, 220], 1)
    }
    // farm outline
    try {
      const f = globalThis.F?.load?.()
      if (f)
        for (let x = f.x0; x < f.x0 + f.size; x++)
          for (let z = f.z0; z < f.z0 + f.size; z++)
            if (x === f.x0 || z === f.z0 || x === f.x0 + f.size - 1 || z === f.z0 + f.size - 1)
              rect(px(x), pz(z), scale, scale, [255, 140, 0], 0.7)
    } catch {}
    // entities
    for (const e of Object.values(bot.entities)) {
      if (
        e === bot.entity ||
        Math.abs(e.position.x - center.x) > radius ||
        Math.abs(e.position.z - center.z) > radius
      )
        continue
      if (e.type === 'player') {
        disc(px(e.position.x), pz(e.position.z), scale + 1, [0, 230, 255])
        text(
          px(e.position.x) + 6,
          pz(e.position.z) - 4,
          (e.username || '')
            .toLowerCase()
            .replace(/[^a-z0-9]/g, '')
            .slice(0, 10),
          [0, 230, 255],
          1
        )
      } else if (e.type === 'hostile')
        disc(px(e.position.x), pz(e.position.z), Math.max(2, scale >> 1), [255, 0, 0])
      else if (['cow', 'sheep', 'pig', 'chicken', 'parrot', 'horse', 'rabbit'].includes(e.name))
        disc(px(e.position.x), pz(e.position.z), Math.max(2, scale >> 1), [255, 160, 210])
    }
    for (const m of [
      ...(globalThis.mapMarkers || []),
      ...(globalThis.mapMarkersFn ? globalThis.mapMarkersFn() : []),
      ...markers
    ]) {
      disc(px(m.x), pz(m.z), scale, m.color || [255, 0, 255])
      if (m.label) text(px(m.x) + 6, pz(m.z) - 4, String(m.label).toLowerCase(), m.color || [255, 0, 255], 1)
    }
    disc(px(bot.entity.position.x), pz(bot.entity.position.z), scale + 2, [255, 255, 255])
    // legend + scale bar
    const ly = PAD + MAP + 3
    rect(PAD, ly + 4, 16 * scale, 3, [255, 255, 255])
    text(PAD + 16 * scale + 4, ly + 1, '16m', [255, 255, 255], 2)
    const info =
      mode === 'height'
        ? `y ${lo}..${hi}`
        : mode === 'light'
          ? `dark ${dark}`
          : mode === 'ores'
            ? Object.entries(oreHits)
                .map(([o, c]) => `${o[0]}${c}`)
                .join(' ')
            : mode
    text(PAD + 16 * scale + 40, ly + 1, `${mode}  ${info}`.slice(0, 48).toLowerCase(), [255, 255, 255], 2)
    const file = path.join(OUT, name || `map-${mode}.png`)
    fs.writeFileSync(file, png(cv.W, cv.H, cv.img))
    return {
      file,
      mode,
      center: center.toString(),
      radius,
      heightRange: [lo, hi],
      darkSpawnable: mode === 'light' ? dark : undefined,
      ores: mode === 'ores' ? oreHits : undefined
    }
  }
  globalThis.M = { render, scan, heightAt, findFlat, summary, computeLight }
  return Object.keys(globalThis.M)
}
