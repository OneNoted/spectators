// Eval body: start the watched "light-all" job (surface gaps, then the cave layer under the work area).
const C = globalThis.lightCenter2 || H.landmark('lightCenter')
const home = H.landmark('home')
const R = globalThis.lightRadius2 || 40
const NAT =
  /^(grass_block|dirt|coarse_dirt|podzol|rooted_dirt|stone|andesite|diorite|granite|tuff|deepslate|calcite|sand|red_sand|gravel|clay|mud|moss_block|snow_block|terracotta|sandstone|cobblestone|cobbled_deepslate)$/
const torchId = mcData.blocksByName.torch.id
const caveAirId = mcData.blocksByName.cave_air.id
const dripAbove = (p, n = 16) => {
  for (let dy = 1; dy <= n; dy++)
    if (/pointed_dripstone/.test(bot.blockAt(p.offset(0, dy, 0))?.name || '')) return true
  return false
}
function surfaceDark() {
  const light = M.computeLight(C, R + 6)
  const g = M.scan(C, R)
  const out = []
  for (let k = 0; k < g.N * g.N; k++) {
    const b = g.blocks[k]
    if (!b || !NAT.test(b.name)) continue
    const a = b.position.offset(0, 1, 0)
    if (
      bot.blockAt(a)?.boundingBox !== 'empty' ||
      bot.blockAt(a.offset(0, 1, 0))?.boundingBox !== 'empty' ||
      /water|lava/.test(bot.blockAt(a)?.name || '')
    )
      continue
    if (dripAbove(a)) continue
    if (light(a) === 0) out.push(b.position)
  }
  return out
}
function caveDark() {
  const light = M.computeLight(C, R + 6)
  const out = []
  const MINY = globalThis.caveMinY ?? C.y - 45
  // findBlocks misses blocks far from its search point -> search from a grid of points at several depths
  const seen = new Map()
  // canyons, ravines and mineshafts are mostly plain air: count any air >=3 below the local surface as underground
  const g = M.scan(C, R)
  const topAt = (x, z) => {
    const i = x - g.x0
    const j = z - g.z0
    return i < 0 || j < 0 || i >= g.N || j >= g.N ? null : g.top[j * g.N + i]
  }
  const airId = mcData.blocksByName.air.id
  for (let dx = -R; dx <= R; dx += 24)
    for (let dz = -R; dz <= R; dz += 24)
      for (let y = C.y - 10; y >= MINY - 10; y -= 24) {
        for (const p of bot.findBlocks({
          matching: [caveAirId, airId],
          maxDistance: 22,
          count: 40000,
          point: new Vec3(C.x + dx, y, C.z + dz)
        })) {
          const b = bot.blockAt(p)
          if (b.type === airId) {
            const top = topAt(p.x, p.z)
            if (top === null || top === -9999 || p.y > top - 3) continue
          }
          seen.set(p.x + ',' + p.y + ',' + p.z, p)
        }
      }
  for (const a of seen.values()) {
    if (Math.abs(a.x - C.x) > R || Math.abs(a.z - C.z) > R || a.y < MINY || a.y > C.y - 4) continue
    const fl = bot.blockAt(a.offset(0, -1, 0))
    const up = bot.blockAt(a.offset(0, 1, 0))
    if (
      !fl ||
      fl.boundingBox !== 'block' ||
      !NAT.test(fl.name) ||
      !up ||
      up.boundingBox !== 'empty' ||
      /water|lava/.test(up.name)
    )
      continue
    if (dripAbove(a)) continue
    if (nearLiquid(a)) continue // the tunneller refuses to dig next to liquid anyway: don't travel there
    if (light(a) === 0) out.push(fl.position)
  }
  return out
}
function nearLiquid(p) {
  for (let dx = -2; dx <= 2; dx++)
    for (let dy = -1; dy <= 2; dy++)
      for (let dz = -2; dz <= 2; dz++)
        if (/water|lava/.test(bot.blockAt(p.offset(dx, dy, dz))?.name || '')) return true
  return false
}
const reach = (cell) => cell.offset(0.5, 0.5, 0.5).distanceTo(bot.entity.position.offset(0, 1.6, 0))
async function regen(ctx) {
  if ((bot.health ?? 20) >= 12) return
  ctx.step('regen (health low)')
  while (bot.food < 20) {
    const f = bot.inventory.items().find((i) => /melon_slice|bread|cooked|beef|porkchop|mutton/.test(i.name))
    if (!f) break
    await bot.equip(f, 'hand')
    try {
      await bot.consume()
    } catch {
      break
    }
  }
  const t = Date.now()
  while ((bot.health ?? 20) < 16 && Date.now() - t < 90000) await ctx.wait(2000)
}
// our own access tunnels are dark 1x2 corridors (= new spawnable spots the next pass would chase): light them as we dig
function trailTorcher() {
  let n = 0
  let prev = bot.entity.position.floored()
  return async () => {
    const here = bot.entity.position.floored()
    const back = prev
    prev = here
    if (++n % 12 || here.y > 60) return
    const fl = bot.blockAt(back.offset(0, -1, 0))
    const t = F.item('torch')
    if (
      !t ||
      F.count('torch') < 12 ||
      !fl ||
      fl.boundingBox !== 'block' ||
      (bot.blockAt(back)?.name !== 'air' && bot.blockAt(back)?.name !== 'cave_air')
    )
      return
    try {
      await bot.equip(t, 'hand')
      await bot.placeBlock(fl, new Vec3(0, 1, 0))
    } catch {}
  }
}
async function torchAt(ctx, ground, label) {
  const cell = ground.offset(0, 1, 0)
  if (bot.blockAt(cell)?.type === torchId) return true
  ctx.step(`→ ${label} ${cell}`, { travelling: true })
  const me = bot.entity.position
  const underground =
    bot.blockAt(me.floored().offset(0, 2, 0))?.boundingBox === 'block' ||
    !bot.blockAt(me.floored().offset(0, 1, 0)) ||
    me.y < 60
  // walking only helps on open ground at roughly the same height; otherwise tunnel straight there
  if (reach(cell) > 4.2 && !underground && Math.abs(cell.y - me.y) <= 4) await F.go(cell, 2.5, 8000)
  ctx.check()
  // don't tunnel under the farm: if the straight line crosses its footprint, walk out on the side facing the target first
  const fb = F.load()
  // only relevant near the surface: the farm guard only protects blocks from y G-3 upward
  if (fb && reach(cell) > 4.6 && bot.entity.position.y >= fb.G - 6) {
    const a = bot.entity.position
    const inBox = (x, z) =>
      x >= fb.x0 - 2 && x <= fb.x0 + fb.size + 1 && z >= fb.z0 - 2 && z <= fb.z0 + fb.size + 1
    let crosses = false
    for (let t = 0; t <= 1; t += 0.05) {
      if (inBox(a.x + (cell.x - a.x) * t, a.z + (cell.z - a.z) * t)) {
        crosses = true
        break
      }
    }
    if (crosses) {
      const cx = fb.x0 + fb.size / 2
      const cz = fb.z0 + fb.size / 2
      const dx = cell.x - cx
      const dz = cell.z - cz
      const d = Math.hypot(dx, dz) || 1
      const out = new Vec3(
        Math.round(cx + (dx / d) * (fb.size / 2 + 4)),
        fb.G + 1,
        Math.round(cz + (dz / d) * (fb.size / 2 + 4))
      )
      ctx.step(`walking out of the farm toward ${label} target`, { travelling: true })
      await F.go(out, 2, 15000)
    }
  }
  if (reach(cell) > 4.6) {
    globalThis.abortTunnel = false
    try {
      await T.tunnelTo(cell, {
        reach: 2,
        maxSteps: Math.round(
          30 +
            1.6 *
              (Math.abs(cell.x - bot.entity.position.x) +
                Math.abs(cell.y - bot.entity.position.y) +
                Math.abs(cell.z - bot.entity.position.z))
        ),
        shouldStop: () => ctx.aborted,
        onStep: trailTorcher()
      })
    } catch (e) {
      ctx.fail('tunnel: ' + e.message.slice(0, 40))
      return false
    }
  }
  ctx.check()
  if (reach(cell) > 4.6) {
    ctx.fail('unreachable')
    return false
  }
  const cur = bot.blockAt(cell)
  if (cur && cur.name !== 'air' && cur.name !== 'cave_air') {
    try {
      await bot.dig(cur, true)
    } catch {}
  }
  const t = F.item('torch')
  if (!t) {
    ctx.abort('out of torches')
    ctx.check()
  }
  await bot.equip(t, 'hand')
  try {
    await bot.placeBlock(bot.blockAt(ground), new Vec3(0, 1, 0))
  } catch {}
  for (let i = 0; i < 10 && bot.blockAt(cell)?.type !== torchId; i++) await sleep(60)
  if (bot.blockAt(cell)?.type === torchId) {
    ctx.ok(`${label} torch ${cell}`)
    return true
  }
  const wrong = bot.blockAt(cell)
  if (wrong && wrong.boundingBox === 'block') {
    // the server placed something else: client/server inventory desync -> take it back, relog for a fresh inventory
    try {
      await bot.dig(wrong, true)
    } catch {}
    globalThis.desyncCount = (globalThis.desyncCount || 0) + 1
    log(`[job] light-all: inventory desync (server placed ${wrong.name}, not a torch) #${globalThis.desyncCount}`)
    if (globalThis.desyncCount >= 2) {
      globalThis.desyncCount = 0
      try {
        N.say('My inventory is out of sync. Reconnecting to place torches again.', { force: true })
      } catch {}
      bot.quit('inventory desync: relogging')
      ctx.abort('relogging for inventory desync')
      ctx.check()
    }
    ctx.fail('inventory desync')
    return false
  }
  ctx.fail('place_failed')
  return false
}
async function phase(ctx, label, finder, maxPasses = 8) {
  const skip = (globalThis.lightSkip = globalThis.lightSkip || new Set())
  let last = 1e9
  for (let pass = 1; pass <= maxPasses; pass++) {
    ctx.check()
    await regen(ctx)
    ctx.step(`${label}: scanning (pass ${pass})`)
    const dark = finder().filter((p) => !skip.has(p.toString()))
    log(`[job] light-all: ${label} pass ${pass}: ${dark.length} dark spawnable spots`)
    ctx.result[label] = dark.length
    if (!dark.length) return 0
    if (dark.length >= last && pass > 2) {
      log(`[job] light-all: ${label} no progress, stopping this phase`)
      return dark.length
    }
    last = dark.length
    // adaptive greedy: after every torch, pick the best next spot from where we are NOW (coverage of the still-dark
    // spots discounted by travel distance), so we finish a pocket before crossing the map
    const man = (a, b) => Math.abs(a.x - b.x) + Math.abs(a.y - b.y) + Math.abs(a.z - b.z)
    let remaining = dark.slice()
    for (let k = 0; k < 8 && remaining.length; k++) {
      ctx.check()
      await ctx.calm()
      await regen(ctx)
      if (F.count('torch') < 10 && F.count('coal') > 0) {
        ctx.step('crafting torches')
        const n = await AP.craftTorches(64).catch(() => 0)
        if (n) log(`[job] light-all: crafted ${n} torches (coal left ${F.count('coal')})`)
      }
      const me = bot.entity.position
      const cand = remaining
        .slice()
        .sort((a, b) => a.distanceTo(me) - b.distanceTo(me))
        .slice(0, 400)
      let best = null
      let bs = -1
      for (const p of cand) {
        const sc = remaining.filter((d) => man(d, p) <= 10).length / (1 + p.distanceTo(me) / 16)
        if (sc > bs) {
          bs = sc
          best = p
        }
      }
      const t0 = Date.now()
      if (!(await torchAt(ctx, best, label))) {
        skip.add(best.toString())
        remaining = remaining.filter((d) => !d.equals(best))
        continue
      }
      remaining = remaining.filter((d) => man(d, best) > 10) // roughly lit now; the next scan has the exact answer
      ctx.result.secsPerTorch = Math.round(
        ((ctx.result.secsPerTorch || 0) * (ctx.okN - 1) + (Date.now() - t0) / 1000) / Math.max(1, ctx.okN)
      )
    }
  }
  return finder().length
}
F.stop()
globalThis.farmPaused = true
return J.run(
  'light-all',
  async (ctx) => {
    try {
      if (!globalThis.skipSurface) ctx.result.surfaceLeft = await phase(ctx, 'surface', surfaceDark)
      ctx.result.caveLeft = await phase(ctx, 'cave', caveDark, 10)
      ctx.step('returning to the farm', { travelling: true })
      for (let attempt = 0; attempt < 4 && bot.entity.position.distanceTo(home) > 10; attempt++) {
        try {
          await F.go(home, 3, 30000)
        } catch {}
        if (bot.entity.position.distanceTo(home) > 10) {
          globalThis.abortTunnel = false
          try {
            await T.tunnelTo(home, { reach: 3, maxSteps: 150 })
          } catch (e) {
            log('[job] light-all: tunnel home: ' + e.message)
          }
        }
      }
    } finally {
      globalThis.farmPaused = false
      F.start()
    }
  },
  { stallMs: 45000, moveMs: 20000 }
)
