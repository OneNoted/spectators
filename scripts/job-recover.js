// Eval body: watched job — after a death, get back to the drop pile and recover gear before it despawns (5 min).
const d = globalThis.lastDeath
if (!d) return { error: 'no recorded death' }
const site = new Vec3(d.x, d.y, d.z)
const deadline = d.t + 285000
const prio = (n) =>
  /_(helmet|chestplate|leggings|boots)$/.test(n)
    ? 0
    : /^(diamond|netherite)_/.test(n)
      ? 1
      : /_(pickaxe|axe|sword|hoe|shovel)$|flint_and_steel|bucket|torch/.test(n)
        ? 2
        : /diamond|emerald|raw_|ingot|lapis|redstone|coal|bread|melon_slice/.test(n)
          ? 3
          : 4
const wear = async () => {
  for (const a of bot.inventory.items().filter((i) => /_(helmet|chestplate|leggings|boots)$/.test(i.name))) {
    const dest = { helmet: 'head', chestplate: 'torso', leggings: 'legs', boots: 'feet' }[a.name.split('_').pop()]
    if (!bot.inventory.slots[{ head: 5, torso: 6, legs: 7, feet: 8 }[dest]]) {
      try {
        await bot.equip(a, dest)
      } catch {}
    }
  }
}
return J.run(
  'recover',
  async (ctx) => {
    ctx.step(`→ death site ${site} (${d.cause || 'unknown cause'})`, { travelling: true })
    for (let a = 0; a < 3 && bot.entity.position.distanceTo(site) > 12 && Date.now() < deadline; a++) {
      await F.go(site, 6, 40000)
      if (bot.entity.position.distanceTo(site) > 12) {
        globalThis.abortTunnel = false
        try {
          await T.tunnelTo(site, {
            reach: 6,
            maxSteps: 260,
            shouldStop: () => ctx.aborted || Date.now() > deadline
          })
        } catch {}
      }
    }
    if (bot.entity.position.distanceTo(site) > 20) {
      ctx.fail('could not get back to the death site in time')
      return
    }
    ctx.step('collecting')
    const skip = new Set()
    while (Date.now() < deadline) {
      ctx.check()
      const items = Object.values(bot.entities)
        .filter((e) => e.name === 'item' && e.position.distanceTo(site) < 24 && !skip.has(e.id))
        .map((e) => ({ e, n: e.getDroppedItem?.()?.name || '?' }))
        .filter((x) => !/lava/.test(bot.blockAt(x.e.position.floored())?.name || ''))
      if (!items.length) break
      items.sort(
        (a, b) =>
          prio(a.n) - prio(b.n) ||
          a.e.position.distanceTo(bot.entity.position) - b.e.position.distanceTo(bot.entity.position)
      )
      const { e, n } = items[0]
      const ok = await F.go(e.position, 0.8, 9000)
      if (!ok && bot.entities[e.id]) {
        globalThis.abortTunnel = false
        try {
          await T.tunnelTo(e.position.floored(), { reach: 1, maxSteps: 30, shouldStop: () => ctx.aborted })
        } catch {}
      }
      await sleep(250)
      if (!bot.entities[e.id]) {
        ctx.ok(`got ${n}`)
        if (/_(helmet|chestplate|leggings|boots)$/.test(n)) await wear()
      } else {
        skip.add(e.id)
        ctx.fail('could not reach item')
      }
    }
    await wear()
    globalThis.lastDeath = null
    ctx.result = {
      armor: [5, 6, 7, 8].map((i) => bot.inventory.slots[i]?.name || null),
      pick: !!F.item('diamond_pickaxe')
    }
  },
  { stallMs: 45000, moveMs: 20000 }
)
