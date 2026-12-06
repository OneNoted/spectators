// Eval body: watched job — mine ore veins until we hold the wanted amounts.
// Prelude: globalThis.oreWant = { redstone: 40, raw_iron: 20 }   (item name -> count wanted in the bag)
const WANT = globalThis.oreWant || { raw_iron: 16 }
// item -> ore blocks + the depths it's common at (search centres)
const ORES = {
  coal: { blocks: ['coal_ore', 'deepslate_coal_ore'], ys: [48, 24, 0] },
  raw_iron: { blocks: ['iron_ore', 'deepslate_iron_ore'], ys: [40, 16, -8] },
  raw_copper: { blocks: ['copper_ore', 'deepslate_copper_ore'], ys: [48, 24] },
  raw_gold: { blocks: ['gold_ore', 'deepslate_gold_ore'], ys: [-16, -40] },
  redstone: { blocks: ['redstone_ore', 'deepslate_redstone_ore'], ys: [-40, -56] },
  lapis_lazuli: { blocks: ['lapis_ore', 'deepslate_lapis_ore'], ys: [0, -24] },
  diamond: { blocks: ['diamond_ore', 'deepslate_diamond_ore'], ys: [-50, -58] }
}
const sp = bot.spawnPoint ?? bot.basePosition
const fb = F.load()
const okPos = (p) =>
  Math.hypot(p.x - sp.x, p.z - sp.z) >= 26 &&
  !(fb && p.x >= fb.x0 - 3 && p.x <= fb.x0 + fb.size + 2 && p.z >= fb.z0 - 3 && p.z <= fb.z0 + fb.size + 2)
const need = () =>
  Object.entries(WANT)
    .filter(([k, v]) => F.count(k) < v)
    .map(([k]) => k)
function find(item) {
  const o = ORES[item]
  const ids = o.blocks.map((n) => mcData.blocksByName[n].id)
  const m = new Map()
  const c = bot.entity.position
  for (let dx = -48; dx <= 48; dx += 24)
    for (let dz = -48; dz <= 48; dz += 24)
      for (const y of o.ys)
        for (const p of bot.findBlocks({
          matching: ids,
          maxDistance: 24,
          count: 300,
          point: new Vec3(c.x + dx, y, c.z + dz)
        }))
          m.set(p.toString(), p)
  return { ids, list: [...m.values()].filter(okPos) }
}
return J.run(
  'ore',
  async (ctx) => {
    const bad = new Set()
    ctx.result.want = WANT
    for (let v = 0; v < 25 && need().length; v++) {
      ctx.check()
      await ctx.calm()
      const me = bot.entity.position
      // nearest vein of anything we still need
      let best = null
      for (const item of need()) {
        const { ids, list } = find(item)
        for (const p of list) {
          if (bad.has(p.toString())) continue
          const d = p.distanceTo(me)
          if (!best || d < best.d) best = { p, d, ids, item }
        }
      }
      if (!best) {
        ctx.fail(`no ${need().join('/')} ore in range`)
        break
      }
      ctx.step(`→ ${best.item} ore ${best.p}`, { travelling: true })
      globalThis.abortTunnel = false
      let reached = false
      try {
        reached = await T.tunnelTo(best.p, {
          reach: 1,
          maxSteps: Math.round(40 + 1.6 * best.d),
          shouldStop: () => ctx.aborted
        })
      } catch {}
      if (!reached) {
        bad.add(best.p.toString())
        ctx.fail('unreachable')
        continue
      }
      const before = F.count(best.item)
      try {
        await T.mineVein(best.p, best.ids, { shouldStop: () => ctx.aborted })
      } catch {}
      await T.collectDrops(5)
      if (F.count(best.item) > before)
        ctx.ok(`+${F.count(best.item) - before} ${best.item} (now ${F.count(best.item)}/${WANT[best.item]})`)
      else {
        bad.add(best.p.toString())
        ctx.fail(`no ${best.item} gained`)
      }
    }
    ctx.result.have = Object.fromEntries(Object.keys(WANT).map((k) => [k, F.count(k)]))
  },
  { stallMs: 60000, moveMs: 20000 }
)
