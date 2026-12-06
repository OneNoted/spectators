// Autopilot: never idle. Every 30s with no job running, start the most useful job. Auto-loaded on connect.
const { countItems } = require('./primitives')

/** Install the idle scheduler. AP.on/off pause or resume scheduling, AP.state holds cooldowns, and AP.craftTorches tops up supplies. */
module.exports = (bot, mcData, log) => {
  const note = (m) => log('[autopilot] ' + m)
  const S = (globalThis.autoState = globalThis.autoState || { emptyUntil: {} })
  if (globalThis.__autopilot) clearInterval(globalThis.__autopilot)
  const clearGrid = () =>
    bot.withHand(async () => {
      if (bot.inventory.selectedItem)
        await bot.clickWindow(bot.inventory.firstEmptyInventorySlot(), 0, 0).catch(() => {})
      for (let s = 1; s <= 4; s++) if (bot.inventory.slots[s]) await bot.clickWindow(s, 0, 1).catch(() => {})
    })
  const inv = (n) => countItems(bot.inventory.slots.slice(9), n)
  async function craftTorches(max = 64) {
    let made = 0
    for (let k = 0; k < 40 && inv('torch') < max && inv('coal') > 0; k++) {
      if (inv('stick') === 0) {
        const pl =
          bot.recipesFor(mcData.itemsByName.jungle_planks.id, null, 1, null)[0] ||
          bot.recipesFor(mcData.itemsByName.oak_planks.id, null, 1, null)[0]
        if (pl && inv('jungle_planks') + inv('oak_planks') < 2) {
          await bot.craft(pl, 1, null).catch(() => {})
          await clearGrid()
        }
        const st = bot.recipesFor(mcData.itemsByName.stick.id, null, 1, null)[0]
        if (!st) break
        await bot.craft(st, 1, null).catch(() => {})
        await clearGrid()
      }
      const r = bot.recipesFor(mcData.itemsByName.torch.id, null, 1, null)[0]
      if (!r) break
      const b = inv('torch')
      await bot.craft(r, 1, null).catch(() => {})
      await new Promise((r) => setTimeout(r, 200))
      await clearGrid()
      if (inv('torch') > b) made += inv('torch') - b
      else break
    }
    return made
  }
  const busy = () => {
    const j = globalThis.J?.status?.()
    return j && !j.done
  }
  const cool = (k, min) => {
    S.emptyUntil[k] = Date.now() + min * 60000
  }
  const ready = (k) => !(S.emptyUntil[k] > Date.now())
  let idleSince = Date.now()
  globalThis.__autopilot = setInterval(async () => {
    try {
      if (!bot.entity || bot._client.ended || globalThis.away || globalThis.sheltered || globalThis.healing || globalThis.autopilotOff) {
        idleSince = Date.now()
        return
      }
      if (globalThis.combat && !globalThis.lastDeath) {
        idleSince = Date.now()
        return
      }
      const foodItems = bot.inventory
        .items()
        .filter((i) => /^(bread|melon_slice|cooked_|baked_potato|carrot|apple)/.test(i.name))
        .reduce((a, i) => a + i.count, 0)
      const VALUABLE =
        /diamond$|^raw_(iron|gold|copper)$|^(lapis_lazuli|redstone|emerald|gold_ingot|iron_ingot|string|bone|gunpowder|obsidian|amethyst_shard|coal_block)$/
      const valuables = bot.inventory
        .items()
        .filter((i) => VALUABLE.test(i.name))
        .reduce((a, i) => a + i.count, 0)
      const needSupply = foodItems < 6 || bot.inventory.emptySlotCount() <= 4 || valuables > 128
      // recovering gear after a death beats everything (items despawn after 5 minutes)
      const ld = globalThis.lastDeath
      if (ld && Date.now() - ld.t < 280000) {
        const j = globalThis.J?.status?.()
        if (j && !j.done && j.name !== 'recover') {
          note(`died — preempting ${j.name} to recover items`)
          globalThis.J.stop()
          return
        }
        if (!j || j.done) {
          note(`-> recover items at ${ld.x},${ld.y},${ld.z}`)
          try {
            globalThis.N?.say?.(`Heading back to recover my items.`, { force: true })
          } catch {}
          await globalThis.J.runFile('scripts/job-recover.js', '')
          return
        }
        return
      }
      if (busy()) {
        idleSince = Date.now()
        const j = globalThis.J.status()
        S.last = j.name
        S.lastOk = j.ok
        if (j.ok > 0) delete S.emptyUntil[j.name] // a run that makes progress lifts any earlier 'came back empty' cooldown (e.g. a resumed job)
        // preempt: almost out of space, or out of food and getting hungry -> stop the job; supply runs next, then the job resumes
        if (j.name !== 'supply' && (bot.inventory.emptySlotCount() <= 2 || (foodItems === 0 && bot.food < 14))) {
          note(
            `preempting ${j.name} for supplies (free slots ${bot.inventory.emptySlotCount()}, food items ${foodItems}, food ${bot.food})`
          )
          S.resumeAfterSupply = j.name
          globalThis.J.stop()
        }
        return
      }
      // remember empty results so we don't thrash (supply always reports ok, so it never cools down unless it fails)
      if (S.last && S.lastOk === 0) {
        cool(S.last, S.last === 'supply' ? 3 : 10)
        S.last = null
      }
      if (Date.now() - idleSince < 30000) return
      idleSince = Date.now()
      if (needSupply && globalThis.F?.load()?.chest && ready('supply')) {
        note(
          `-> supply (food items ${foodItems}, free slots ${bot.inventory.emptySlotCount()}, valuables ${valuables})`
        )
        S.last = 'supply'
        await globalThis.J.runFile('scripts/job-supply.js', '')
        return
      }
      if (inv('torch') < 40 && inv('coal') > 0) {
        const n = await craftTorches(64)
        if (n) note(`crafted ${n} torches`)
      }
      if (inv('torch') < 24 && inv('coal') < 8 && ready('coal')) {
        note('low on torches/coal -> coal job')
        S.last = 'coal'
        await globalThis.J.runFile('scripts/job-coal.js', '')
        return
      }
      if (ready('light-all') && inv('torch') >= 8) {
        note('-> light-all (dark ground/caves/canyons near the farm)')
        S.last = 'light-all'
        await globalThis.J.runFile(
          'scripts/job-light.js',
          'globalThis.skipSurface = false; globalThis.caveMinY = H.world.caveMinY;'
        )
        return
      }
      if (ready('spawners')) {
        note('-> spawners')
        S.last = 'spawners'
        await globalThis.J.runFile('scripts/job-spawners.js', '')
        return
      }
      // nothing pressing: tend the farm and stand guard near it
      const f = globalThis.F?.load?.()
      if (f) {
        note('nothing pressing -> tending the farm')
        globalThis.farmPaused = false
        globalThis.F.start()
        globalThis.F.tick().catch(() => {})
      }
    } catch (e) {
      note('error: ' + e.message)
    }
  }, 10000)
  globalThis.AP = {
    state: S,
    craftTorches,
    off: () => {
      globalThis.autopilotOff = true
    },
    on: () => {
      globalThis.autopilotOff = false
    }
  }
  return { autopilot: true }
}
