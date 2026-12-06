// Eval body: watched job — break every mob spawner within 70 blocks of the farm, closest first.
// On arrival: torch the surroundings (stops spawns while we work), then break the spawner with the pickaxe.
const farm = H.landmark('spawnerCenter')
const id = mcData.blocksByName.spawner.id
const torchId = mcData.blocksByName.torch.id
function spawners() {
  const found = new Map()
  for (let dx = -72; dx <= 72; dx += 24)
    for (let dz = -72; dz <= 72; dz += 24)
      for (const y of [60, 36, 12, -12, -36])
        for (const p of bot.findBlocks({
          matching: [id],
          maxDistance: 26,
          count: 50,
          point: new Vec3(farm.x + dx, y, farm.z + dz)
        }))
          found.set(p.toString(), p)
  return [...found.values()].filter((p) => Math.hypot(p.x - farm.x, p.z - farm.z) <= 70)
}
const reach = (c) => c.offset(0.5, 0.5, 0.5).distanceTo(bot.entity.position.offset(0, 1.6, 0))
async function torchAround(s) {
  let placed = 0
  for (const [dx, dz] of [
    [2, 0],
    [-2, 0],
    [0, 2],
    [0, -2],
    [2, 2],
    [-2, -2]
  ]) {
    const ground = s.offset(dx, -1, dz)
    const cell = ground.offset(0, 1, 0)
    if (
      bot.blockAt(ground)?.boundingBox !== 'block' ||
      (bot.blockAt(cell)?.name !== 'air' && bot.blockAt(cell)?.name !== 'cave_air')
    )
      continue
    if (reach(cell) > 4.5) continue
    const t = F.item('torch')
    if (!t) break
    await bot.equip(t, 'hand')
    try {
      await bot.placeBlock(bot.blockAt(ground), new Vec3(0, 1, 0))
    } catch {}
    await sleep(150)
    if (bot.blockAt(cell)?.type === torchId) placed++
  }
  return placed
}
return J.run(
  'spawners',
  async (ctx) => {
    const list = spawners()
    ctx.result.found = list.length
    log(`[job] spawners: ${list.length} spawners within 70 of the farm`)
    // nearest-first from wherever we are now; a target interrupted by a fight goes back in the queue (max 2 retries)
    const queue = [...list]
    const tries = new Map()
    const inCombat = () => globalThis.combat || Date.now() - (globalThis.combatEnded || 0) < 4000
    const retry = (s, why) => {
      const n = (tries.get(s.toString()) || 0) + 1
      tries.set(s.toString(), n)
      if (inCombat() && n <= 2) {
        log(`[job] spawners: ${why} at ${s} during a fight, will retry`)
        queue.push(s)
        return true
      }
      ctx.fail(why)
      return false
    }
    while (queue.length) {
      ctx.check()
      await ctx.calm()
      queue.sort((a, b) => a.distanceTo(bot.entity.position) - b.distanceTo(bot.entity.position))
      const s = queue.shift()
      if (bot.blockAt(s)?.type !== id) {
        ctx.ok(`already gone ${s}`)
        continue
      }
      if ((bot.health ?? 20) < 14) {
        ctx.step('regen before next spawner')
        const t = Date.now()
        while ((bot.health ?? 20) < 18 && Date.now() - t < 90000) await ctx.wait(2000)
      }
      ctx.step(`→ spawner ${s}`, { travelling: true })
      globalThis.abortTunnel = false
      try {
        await T.tunnelTo(s, { reach: 2, maxSteps: 140, shouldStop: () => ctx.aborted })
      } catch (e) {
        retry(s, 'tunnel: ' + e.message.slice(0, 30))
        continue
      }
      ctx.check()
      if (reach(s) > 4.5) {
        retry(s, 'unreachable')
        continue
      }
      ctx.step(`torching around ${s}`)
      const t = await torchAround(s)
      ctx.step(`breaking spawner ${s}`)
      const pick = F.item('diamond_pickaxe') || F.item('iron_pickaxe')
      if (pick) await bot.equip(pick, 'hand')
      try {
        await bot.dig(bot.blockAt(s), true)
      } catch (e) {
        retry(s, 'dig: ' + e.message.slice(0, 30))
        continue
      }
      await sleep(400)
      if (bot.blockAt(s)?.type !== id) {
        ctx.ok(`broke spawner ${s} (+${t} torches)`)
        try {
          N.say(
            `popped a ${s.y < 0 ? 'deepslate ' : ''}dungeon spawner at ${s.x} ${s.y} ${s.z} 💀 ${queue.length} left under spawn`
          )
        } catch {}
      } else retry(s, 'still there')
    }
    ctx.step('heading back to the farm', { travelling: true })
    for (let a = 0; a < 3 && bot.entity.position.distanceTo(farm) > 10; a++) {
      try {
        await F.go(farm.offset(0, 1, 7), 3, 30000)
      } catch {}
      if (bot.entity.position.distanceTo(farm) > 10) {
        globalThis.abortTunnel = false
        try {
          await T.tunnelTo(farm.offset(0, 1, 7), { reach: 3, maxSteps: 150 })
        } catch {}
      }
    }
  },
  { stallMs: 60000, moveMs: 20000 }
)
