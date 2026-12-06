// Survival guards, hot-loaded: air (anti-drowning), water-avoiding paths.
/** Install the per-session survival reflexes and expose G.panicBox, G.leaveShelter and G.sweep. Jobs may sweep between tunnel steps. */
module.exports = (bot, mcData, log) => {
  if (globalThis.__airGuard) clearInterval(globalThis.__airGuard)
  let surfacing = false
  globalThis.__airGuard = setInterval(() => {
    if (!bot.entity || bot._client.ended) return
    const air = bot.oxygenLevel ?? 20
    const wet =
      bot.entity.isInWater || /water/.test(bot.blockAt(bot.entity.position.offset(0, 1.6, 0))?.name || '')
    if (wet && air < 12 && !surfacing) {
      surfacing = true
      log(`[guard] air ${air}/20 underwater — surfacing`)
      try {
        bot.pathfinder.setGoal(null)
      } catch {}
      bot.clearControlStates()
      bot.look(bot.entity.yaw, Math.PI / 2, true).catch(() => {}) // look up
      bot.setControlState('jump', true)
    }
    if (surfacing && (!wet || air >= 19)) {
      surfacing = false
      bot.setControlState('jump', false)
      log(`[guard] breathing again (air ${air})`)
    }
    globalThis.underwaterDanger = surfacing
  }, 200)
  // ---- one hand, one queue ----
  // Concurrent equips (job + combat reflex + auto-eat + sweepers) interleave window clicks; the 26.3 server rejects
  // the out-of-order ones and our inventory view drifts (it then places cobble instead of a torch). Serialize them.
  if (!bot.__equipOrig) {
    bot.__equipOrig = bot.equip.bind(bot)
    const { AsyncLocalStorage } = require('node:async_hooks')
    const hand = new AsyncLocalStorage()
    const clickWindow = bot.clickWindow.bind(bot)
    let chain = Promise.resolve()
    bot.withHand = (fn) => {
      // equip and cursor transactions can themselves call clickWindow. Reuse their turn.
      if (hand.getStore()?.active) return Promise.resolve().then(fn)
      const run = async () => {
        if (bot._client.ended) throw new Error('disconnected')
        let timer
        const turn = { active: true }
        try {
          const deadline = new Promise((resolve, reject) => {
            timer = setTimeout(() => reject(new Error('hand op timed out')), 8000)
          })
          return await Promise.race([hand.run(turn, fn), deadline])
        } finally {
          turn.active = false
          clearTimeout(timer)
        }
      }
      const result = chain.then(run, run)
      chain = result.catch(() => {})
      return result
    }
    bot.equip = (...args) => bot.withHand(() => bot.__equipOrig(...args))
    bot.clickWindow = (...args) => bot.withHand(() => clickWindow(...args))
  }
  // ---- death prevention ----
  if (globalThis.__lifeGuard) clearInterval(globalThis.__lifeGuard)
  const { Vec3 } = require('vec3')
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
  const hostilesNear = (r) =>
    Object.values(bot.entities).filter(
      (e) => e.type === 'hostile' && e.position.distanceTo(bot.entity.position) < r
    )
  const night = () => {
    const t = bot.time?.timeOfDay ?? 0
    return t >= 12542 && t <= 23460
  }
  let boxing = false
  let foodWarned = 0
  async function panicBox() {
    if (boxing) return
    boxing = true
    try {
      bot.pathfinder.setGoal(null)
      bot.clearControlStates()
      const f = bot.entity.position.floored()
      const cells = [
        [1, 0, 0],
        [-1, 0, 0],
        [0, 0, 1],
        [0, 0, -1],
        [1, 1, 0],
        [-1, 1, 0],
        [0, 1, 1],
        [0, 1, -1],
        [0, 2, 0]
      ].map(([a, b, c]) => f.offset(a, b, c))
      let placed = 0
      for (const c of cells) {
        const cur = bot.blockAt(c)
        if (cur && cur.boundingBox === 'block') continue
        const item = bot.inventory
          .items()
          .find((i) =>
            /^(dirt|cobblestone|cobbled_deepslate|jungle_log|oak_log|birch_log|andesite|granite|diorite)$/.test(
              i.name
            )
          )
        if (!item) break
        await bot.equip(item, 'hand')
        for (const face of [
          new Vec3(0, -1, 0),
          new Vec3(1, 0, 0),
          new Vec3(-1, 0, 0),
          new Vec3(0, 0, 1),
          new Vec3(0, 0, -1),
          new Vec3(0, 1, 0)
        ]) {
          const ref = c.plus(face)
          const rb = bot.blockAt(ref)
          if (!rb || rb.boundingBox !== 'block') continue
          try {
            await bot.placeBlock(rb, face.scaled(-1))
          } catch {}
          if (bot.blockAt(c)?.boundingBox === 'block') {
            placed++
            break
          }
        }
      }
      log(`[guard] night shelter: walled in (${placed} blocks placed)`)
      globalThis.sheltered = { at: f, cells: cells.map((c) => [c.x, c.y, c.z]) }
    } finally {
      boxing = false
    }
  }
  async function leaveShelter() {
    const s = globalThis.sheltered
    if (!s) return
    globalThis.sheltered = null
    for (const [x, y, z] of s.cells) {
      const b = bot.blockAt(new Vec3(x, y, z))
      if (b && /dirt|cobble|_log|andesite|granite|diorite/.test(b.name)) {
        try {
          await bot.dig(b, true)
        } catch {}
      }
    }
    log('[guard] morning: left the shelter')
  }
  globalThis.__lifeGuard = setInterval(() => {
    if (!bot.entity || bot._client.ended) return
    const hp = bot.health ?? 20
    // 1) emergency logout — an offline player can't be hurt
    if (hp <= 6 && hostilesNear(10).length && Date.now() - (globalThis.lastEmergency || 0) > 60000) {
      globalThis.lastEmergency = Date.now()
      log(
        `[guard] EMERGENCY: health ${hp.toFixed(1)} with ${hostilesNear(10)
          .map((e) => e.name)
          .join(',')} nearby -> disconnecting`
      )
      bot.quit('emergency: low health')
      return
    }
    // 2) hurt with hostiles around (e.g. right after an emergency relog, while logging out again is on
    //    cooldown): stop the job, wall in, and heal before doing anything else
    if (hp <= 10 && hostilesNear(12).length && !globalThis.sheltered && !boxing) {
      log(
        `[guard] HURT (${hp.toFixed(1)} hp) with ${hostilesNear(12)
          .map((e) => e.name)
          .join(',')} nearby: walling in to heal`
      )
      globalThis.healing = true
      try {
        if (globalThis.job && !globalThis.job.done) globalThis.job.abort('walling in to heal', 'STOP')
      } catch {}
      panicBox().catch(() => {})
      return
    }
    if (globalThis.healing && globalThis.sheltered && hp >= 18) {
      globalThis.healing = false
      log('[guard] healed up, leaving the shelter')
      leaveShelter().catch(() => {})
      return
    }
    // 3) night shelter
    if (night() && !globalThis.sheltered && hp < 14 && hostilesNear(12).length && !globalThis.task)
      panicBox().catch(() => {})
    if (!night() && globalThis.sheltered && !globalThis.healing) leaveShelter().catch(() => {})
    // 4) food watch
    const real = bot.inventory
      .items()
      .filter((i) => mcData.foodsByName[i.name] && !/rotten_flesh|spider_eye|poisonous/.test(i.name))
      .reduce((a, i) => a + i.count, 0)
    if (real < 2 && Date.now() - foodWarned > 120000) {
      foodWarned = Date.now()
      log(`[guard] LOW FOOD: ${real} real food left (food bar ${bot.food})`)
    }
  }, 500)
  // items sometimes land in the offhand (slot 45) on 26.3, where inventory.items() can't see them -> move them back
  if (globalThis.__offhandSweep) clearInterval(globalThis.__offhandSweep)
  globalThis.__offhandSweep = setInterval(() => {
    if (!bot.entity || bot._client.ended || bot.currentWindow) return
    const off = bot.inventory.slots[45]
    if (off && off.name !== 'shield' && bot.inventory.emptySlotCount() > 0)
      bot.withHand(() => bot.clickWindow(45, 0, 1)).catch(() => {})
  }, 5000)
  // ---- fight back: whoever just damaged us becomes the combat target ----
  if (globalThis.__dmgHandler) bot._client.removeListener('damage_event', globalThis.__dmgHandler)
  globalThis.__dmgHandler = (p) => {
    if (!bot.entity || p.entityId !== bot.entity.id) return
    // The damage packet reserves zero for no attacker and encodes entity IDs plus one.
    const att = bot.entities[(p.sourceCauseId || 0) - 1] || bot.entities[(p.sourceDirectId || 0) - 1]
    let src = att
    if (src && /arrow|trident|fireball|small_fireball/.test(src.name || '')) src = null // the projectile, not the shooter
    if (!src)
      src = Object.values(bot.entities)
        .filter((e) => e.type === 'hostile' && e.position.distanceTo(bot.entity.position) < 20)
        .sort((a, b) => a.position.distanceTo(bot.entity.position) - b.position.distanceTo(bot.entity.position))[0]
    if (!src || src === bot.entity) return
    // keep fighting the current target instead of flip-flopping between attackers (it never finished either);
    // switch only if the current one is gone/far, or a creeper is about to blow up next to us
    const cur = globalThis.combat && bot.entities[globalThis.combat.id]
    const switchOk =
      !cur ||
      cur.position.distanceTo(bot.entity.position) > 6 ||
      (src.name === 'creeper' && cur.name !== 'creeper' && src.position.distanceTo(bot.entity.position) < 4)
    if (globalThis.combat?.id !== src.id && switchOk) {
      globalThis.combat = {
        id: src.id,
        name: src.username || src.name,
        player: src.type === 'player',
        since: Date.now()
      }
      log(`[combat] attacked by ${globalThis.combat.name} — fighting back`)
    } else if (globalThis.combat && globalThis.combat.id !== src.id) globalThis.combat.queue = src.id
  }
  bot._client.on('damage_event', globalThis.__dmgHandler)
  if (globalThis.__combatLoop) clearInterval(globalThis.__combatLoop)
  let swing = 0
  globalThis.__combatLoop = setInterval(async () => {
    const c = globalThis.combat
    if (!c || !bot.entity || bot._client.ended) return
    const e = bot.entities[c.id]
    const done = (why) => {
      log(`[combat] ${c.name}: ${why}`)
      globalThis.combat = null
      globalThis.combatEnded = Date.now()
      bot.clearControlStates()
      setTimeout(() => {
        if (!globalThis.combat) globalThis.abortTunnel = false
      }, 1500)
    }
    if (!e) {
      const q = c.queue && bot.entities[c.queue]
      if (q && q.position.distanceTo(bot.entity.position) < 16) {
        globalThis.combat = { id: q.id, name: q.name, player: q.type === 'player', since: Date.now() }
        log(`[combat] ${c.name} down, next: ${q.name}`)
        return
      }
      return done('gone/dead')
    }
    const d = e.position.distanceTo(bot.entity.position)
    if ((bot.health ?? 20) <= 7) return done('health too low, letting the emergency guard handle it')
    if (d > (c.player ? 5 : 18) || Date.now() - c.since > 45000) return done('out of range')
    globalThis.abortTunnel = true
    try {
      bot.pathfinder.setGoal(null)
    } catch {}
    await bot.lookAt(e.position.offset(0, (e.height || 1.8) * 0.8, 0), true).catch(() => {})
    if (d > 3 && !c.player) {
      bot.setControlState('forward', true)
      bot.setControlState('sprint', true)
      bot.setControlState('jump', bot.entity.isCollidedHorizontally)
    } else bot.clearControlStates()
    // creepers: hit-and-run, and back off entirely while one is ignited (fuse metadata) instead of tanking the blast
    if (e.name === 'creeper') {
      const lit = Object.values(e.metadata || {}).some((v) => v === 1) && e.metadata?.[16] === 1
      if (lit || d < 2.2) {
        await bot.lookAt(e.position.offset(0, 1, 0), true).catch(() => {})
        bot.clearControlStates()
        bot.setControlState('back', true)
        bot.setControlState('sprint', false)
        setTimeout(() => bot.setControlState('back', false), 600)
        if (lit) return
      }
    }
    if (bot.usingHeldItem) return // mid-bite: swapping to the weapon cancels the eat and wastes the food
    if (d <= 3.2 && Date.now() - swing > 650) {
      swing = Date.now()
      const w =
        bot.inventory.items().find((i) => /_sword$/.test(i.name)) ||
        bot.inventory.items().find((i) => i.name === 'diamond_axe') ||
        bot.inventory.items().find((i) => /_axe$/.test(i.name))
      if (w && bot.heldItem?.name !== w.name) await bot.equip(w, 'hand').catch(() => {})
      bot.attack(e)
    }
  }, 250)
  // hover detector: 26.3 physics sometimes desyncs and the bot floats mid-air (onGround false, y frozen) forever.
  // Nothing moves until a relog, so catch it in ~8s instead of waiting for the STUCK escalation (~80s).
  if (globalThis.__hoverGuard) clearInterval(globalThis.__hoverGuard)
  let hov = { y: null, since: 0, nudged: false }
  globalThis.__hoverGuard = setInterval(() => {
    if (!bot.entity || bot._client.ended) return
    const e = bot.entity
    const f = e.position.floored()
    const climbable = /ladder|vine|scaffolding|water|lava|bubble|cobweb|powder_snow/.test(
      (bot.blockAt(f)?.name || '') + (bot.blockAt(f.offset(0, 1, 0))?.name || '')
    )
    const below = bot.blockAt(f.offset(0, -1, 0))
    const gap = e.position.y - f.y
    const floating =
      !e.onGround && !climbable && !e.isInWater && below?.boundingBox === 'block' && gap > 0.05 && gap < 0.99
    if (!floating || hov.y === null || Math.abs(e.position.y - hov.y) > 0.01) {
      hov = { y: floating ? e.position.y : null, since: Date.now(), nudged: false }
      return
    }
    const secs = (Date.now() - hov.since) / 1000
    if (secs > 3 && !hov.nudged) {
      hov.nudged = true
      log(`[guard] HOVER at ${f} (y ${e.position.y.toFixed(3)}): nudging`)
      try {
        bot.pathfinder.setGoal(null)
        bot.clearControlStates()
        bot.setControlState('jump', true)
        setTimeout(() => bot.setControlState('jump', false), 300)
      } catch {}
    }
    if (secs > 8) {
      log(`[guard] HOVER: still frozen in mid-air at ${f} after ${secs | 0}s — relogging for fresh physics`)
      hov = { y: null, since: Date.now(), nudged: false }
      try {
        bot.quit('hover desync: relogging')
      } catch {}
    }
  }, 1000)
  // junk sweeper: tunnelling fills the bag with rubble; toss it when space runs low (keep one stack of cobble for scaffolding)
  // 26.3: dropping by window click (slot -999, what tossStack does) is rejected server-side — the item stays and our
  // inventory view desyncs. Drop from the hand instead, like pressing ctrl+Q (player action DROP_ALL_ITEMS).
  const DROP_ALL = bot.supportFeature?.('playerActionHasChangeDestroyDirection') ? 4 : 3
  async function dropStack(it) {
    await bot.equip(it, 'hand')
    await sleep(150)
    if (bot.heldItem?.name !== it.name) return 0
    const n = bot.heldItem.count
    bot._client.write('block_dig', { status: DROP_ALL, location: new Vec3(0, 0, 0), face: 0, sequence: 0 })
    for (let i = 0; i < 10 && bot.heldItem?.name === it.name; i++) await sleep(100)
    return bot.heldItem?.name === it.name ? 0 : n
  }
  const JUNK =
    /^(andesite|granite|diorite|tuff|cobbled_deepslate|gravel|flint|calcite|netherrack|rotten_flesh|spider_eye|sulfur_spike)$/
  if (globalThis.__junkSweep) clearInterval(globalThis.__junkSweep)
  let sweeping = false
  // Swapping the hand from a timer raced with jobs placing torches (the server placed andesite instead of a torch),
  // so during a job this only runs at safe points: tunnelTo calls G.sweep() between steps. The timer covers idle time.
  globalThis.__junkSweep = setInterval(() => {
    if (!(globalThis.job && !globalThis.job.done)) sweep().catch(() => {})
  }, 20000)
  async function sweep() {
    if (
      sweeping ||
      !bot.entity ||
      bot._client.ended ||
      bot.currentWindow ||
      bot.inventory.emptySlotCount() >= 6 ||
      globalThis.combat ||
      bot.targetDigBlock ||
      bot.usingHeldItem
    )
      return
    sweeping = true
    try {
      const prev = bot.heldItem?.name
      // throw it behind us (we usually keep tunnelling forward) so we don't walk over it and pick it back up
      await bot.look(bot.entity.yaw + Math.PI, -0.3, true).catch(() => {})
      let keptCobble = 0
      let tossed = 0
      for (const it of [...bot.inventory.items()]) {
        if (bot.inventory.emptySlotCount() >= 10) break
        if (it.name === 'cobblestone') {
          if (keptCobble + it.count <= 64) {
            keptCobble += it.count
            continue
          }
        } else if (!JUNK.test(it.name)) continue
        try {
          tossed += await dropStack(it)
        } catch {}
      }
      if (prev) {
        const back = bot.inventory.items().find((i) => i.name === prev)
        if (back) await bot.equip(back, 'hand').catch(() => {})
      }
      if (tossed) log(`[guard] dropped ${tossed} junk blocks, ${bot.inventory.emptySlotCount()} slots free`)
    } finally {
      sweeping = false
    }
  }
  // remember every death so the autopilot can go get the items back
  if (globalThis.__deathHandler) bot.removeListener('death', globalThis.__deathHandler)
  globalThis.__deathHandler = () => {
    const p = bot.entity.position
    globalThis.lastDeath = {
      x: Math.floor(p.x),
      y: Math.floor(p.y),
      z: Math.floor(p.z),
      t: Date.now(),
      cause: globalThis.lastDeathMsg || null
    }
    log(
      `[guard] died at ${globalThis.lastDeath.x},${globalThis.lastDeath.y},${globalThis.lastDeath.z} — recovery queued`
    )
  }
  bot.on('death', globalThis.__deathHandler)
  if (globalThis.__deathMsg) bot.removeListener('messagestr', globalThis.__deathMsg)
  globalThis.__deathMsg = (m) => {
    if (
      bot.username &&
      m.startsWith(bot.username + ' ') &&
      /was |died|drowned|fell|burned|blew|skewered|withered|starved|suffocated|tried to swim/.test(m)
    )
      globalThis.lastDeathMsg = m
  }
  bot.on('messagestr', globalThis.__deathMsg)
  globalThis.G = { panicBox, leaveShelter, sweep }

  const mv = bot.pathfinder.movements
  if ('liquidCost' in mv) mv.liquidCost = 15 // prefer walking around water
  return { airGuard: true, liquidCost: mv.liquidCost }
}
