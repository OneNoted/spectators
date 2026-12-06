// Eval body: watched job — mine coal veins near the bot until we have WANT coal (default 40).
const WANT = globalThis.coalWant || 40
const ids = ['coal_ore', 'deepslate_coal_ore'].map((n) => mcData.blocksByName[n].id)
const sp = bot.spawnPoint ?? bot.basePosition
const fb = F.load()
const ok = (p) =>
  Math.hypot(p.x - sp.x, p.z - sp.z) >= 26 &&
  !(fb && p.x >= fb.x0 - 3 && p.x <= fb.x0 + fb.size + 2 && p.z >= fb.z0 - 3 && p.z <= fb.z0 + fb.size + 2)
function ores() {
  const m = new Map()
  const c = bot.entity.position
  for (let dx = -48; dx <= 48; dx += 24)
    for (let dz = -48; dz <= 48; dz += 24)
      for (const dy of [0, -20, -40])
        for (const p of bot.findBlocks({
          matching: ids,
          maxDistance: 24,
          count: 400,
          point: c.offset(dx, dy, dz)
        }))
          m.set(p.toString(), p)
  return [...m.values()].filter(ok)
}
return J.run(
  'coal',
  async (ctx) => {
    const bad = new Set()
    for (let v = 0; v < 12 && F.count('coal') < WANT; v++) {
      ctx.check()
      const me = bot.entity.position
      const ore = ores()
        .filter((p) => !bad.has(p.toString()))
        .sort((a, b) => a.distanceTo(me) - b.distanceTo(me))[0]
      if (!ore) {
        ctx.fail('no coal in range')
        break
      }
      ctx.step(`→ coal ${ore}`, { travelling: true })
      globalThis.abortTunnel = false
      let reached = false
      try {
        reached = await T.tunnelTo(ore, { reach: 1, maxSteps: 90, shouldStop: () => ctx.aborted })
      } catch {}
      if (!reached) {
        bad.add(ore.toString())
        ctx.fail('unreachable')
        continue
      }
      const before = F.count('coal')
      try {
        await T.mineVein(ore, ids, { shouldStop: () => ctx.aborted })
      } catch {}
      await T.collectDrops(5)
      if (F.count('coal') > before) ctx.ok(`+${F.count('coal') - before} coal (now ${F.count('coal')})`)
      else {
        bad.add(ore.toString())
        ctx.fail('no coal gained')
      }
    }
    ctx.result.coal = F.count('coal')
  },
  { stallMs: 60000, moveMs: 20000 }
)
