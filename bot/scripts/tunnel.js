const { gotoWithTimeout } = require('./primitives')

/** Install T for protected tunnelling. tunnelTo and ascendTo take block coordinates and stop callbacks. mineVein only follows adjacent ore. */
module.exports = (bot, mcData, log) => {
  const { goals } = require('mineflayer-pathfinder')
  const { Vec3 } = require('vec3')
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
  const AIR = new Set(['air', 'cave_air', 'void_air'])
  const LIQUID = new Set(['water', 'lava', 'bubble_column'])
  const FALLING = new Set([
    'gravel',
    'sand',
    'red_sand',
    'suspicious_gravel',
    'suspicious_sand',
    'pointed_dripstone'
  ])
  const FACES = [
    new Vec3(1, 0, 0),
    new Vec3(-1, 0, 0),
    new Vec3(0, 1, 0),
    new Vec3(0, -1, 0),
    new Vec3(0, 0, 1),
    new Vec3(0, 0, -1)
  ]
  const stats = { steps: 0, dug: 0, fallbacks: 0, ms: 0 }
  const isAir = (p) => {
    const b = bot.blockAt(p)
    return b && (AIR.has(b.name) || b.boundingBox === 'empty') && !LIQUID.has(b.name)
  }
  const solid = (p) => {
    const b = bot.blockAt(p)
    return b && b.boundingBox === 'block'
  }

  function bestTool(block) {
    const kind = (i) => i.name.slice(i.name.lastIndexOf('_') + 1)
    const TIER = ['wooden', 'stone', 'golden', 'copper', 'iron', 'diamond', 'netherite']
    return (
      bot.inventory
        .items()
        .filter((i) => /_(pickaxe|axe|shovel)$/.test(i.name))
        .filter((i) => !block.harvestTools || block.harvestTools[i.type])
        .filter(
          (i) => block.material === 'mineable/' + kind(i) || (block.harvestTools && block.harvestTools[i.type])
        )
        .sort((a, b) => TIER.indexOf(b.name.split('_')[0]) - TIER.indexOf(a.name.split('_')[0]))[0] || null
    )
  }

  // Would breaking p expose lava/water (other than into cells we are clearing anyway)?
  function exposesLiquid(p, clearing) {
    for (const f of FACES) {
      const q = p.plus(f)
      if (clearing.some((c) => c.equals(q))) continue
      const b = bot.blockAt(q)
      if (b && LIQUID.has(b.name)) return true
    }
    return false
  }

  // Only ever dig natural terrain. Anything that could be part of a build makes the tunnel detour.
  const NATURAL =
    /^(stone|deepslate|cobbled_deepslate|tuff|granite|diorite|andesite|calcite|dripstone_block|dirt|coarse_dirt|rooted_dirt|grass_block|podzol|mycelium|mud|clay|gravel|sand|red_sand|sandstone|red_sandstone|snow_block|snow|ice|packed_ice|netherrack|soul_sand|soul_soil|blackstone|basalt|smooth_basalt|end_stone|terracotta|[a-z_]*_terracotta|moss_block|sculk|short_grass|tall_grass|fern|large_fern|glow_lichen|moss_carpet|[a-z_]*_ore|raw_[a-z]+_block|amethyst_block|budding_amethyst|infested_[a-z_]+|suspicious_(sand|gravel)|pointed_dripstone|obsidian)$/
  function isNatural(b) {
    return b && NATURAL.test(b.name) && !/^(cobblestone|stone_bricks)$/.test(b.name)
  }
  // abandoned mineshafts are world generation, not builds: wood/fence/rail deep underground with cobwebs or rails nearby
  function isMineshaft(b) {
    // dungeon walls: cobblestone / mossy cobblestone deep underground next to a spawner
    if (
      b &&
      b.position.y < 55 &&
      /^(cobblestone|mossy_cobblestone)$/.test(b.name) &&
      bot.findBlock({ matching: mcData.blocksByName.spawner.id, maxDistance: 7, point: b.position })
    )
      return true
    if (
      !b ||
      b.position.y >= 55 ||
      !/^(oak_planks|dark_oak_planks|oak_fence|dark_oak_fence|rail|cobweb|oak_log|dark_oak_log)$/.test(b.name)
    )
      return false
    for (let dx = -6; dx <= 6; dx += 2)
      for (let dy = -3; dy <= 3; dy++)
        for (let dz = -6; dz <= 6; dz += 2)
          if (/^(cobweb|rail)$/.test(bot.blockAt(b.position.offset(dx, dy, dz))?.name || '')) return true
    return false
  }
  let lastWhy = ''
  // why we must not dig block b at p (null = fine). Shared by digCell (which logs it) and the detour planner.
  function refusal(p, b) {
    if (LIQUID.has(b.name)) return `it is ${b.name}`
    const mine =
      globalThis.myBlocks?.has?.(p.toString()) ||
      (p.y < 45 &&
        /^(cobblestone|mossy_cobblestone|dirt|cobbled_deepslate|granite|andesite|diorite)$/.test(b.name))
    if (!isNatural(b) && !isMineshaft(b) && !mine) return `${b.name} is not natural terrain`
    // never dig under hanging dripstone: breaking supports/vibrations drop stalactites (killed the bot once)
    for (let dy = 1; dy <= 12; dy++) {
      if (/pointed_dripstone/.test(bot.blockAt(p.offset(0, dy, 0))?.name || '')) return 'dripstone overhead'
    }
    const fb = globalThis.F?.load?.()
    if (
      fb &&
      p.x >= fb.x0 - 1 &&
      p.x <= fb.x0 + fb.size &&
      p.z >= fb.z0 - 1 &&
      p.z <= fb.z0 + fb.size &&
      p.y >= fb.G - 3
    )
      return 'inside the farm'
    const sp = bot.spawnPoint ?? bot.basePosition
    if (sp && Math.hypot(p.x - sp.x, p.z - sp.z) < (globalThis.protectRadius ?? 24) && p.y > 40)
      return 'protected area around spawn/house'
    return null
  }
  async function digCell(p) {
    for (let guard = 0; guard < 12; guard++) {
      // falling blocks can refill the cell
      const b = bot.blockAt(p)
      if (!b || AIR.has(b.name) || b.boundingBox === 'empty') return true
      const no = refusal(p, b)
      if (no) {
        lastWhy = no
        if (!LIQUID.has(b.name)) log(`[tunnel] refusing to dig ${b.name} at ${p} (${no})`)
        return false
      }
      const tool = bestTool(b)
      if (tool && bot.heldItem?.name !== tool.name) await bot.equip(tool, 'hand')
      await bot.dig(b, true)
      stats.dug++
      if (!FALLING.has(bot.blockAt(p.offset(0, 1, 0))?.name)) {
        await sleep(50)
        if (isAir(p)) return true
      }
      await sleep(250)
    }
    return isAir(p)
  }

  const SCAFFOLD = [
    'cobblestone',
    'cobbled_deepslate',
    'dirt',
    'netherrack',
    'andesite',
    'diorite',
    'granite',
    'tuff',
    'stone',
    'deepslate'
  ]
  // Put a block into `cell` (an empty floor cell) by clicking any solid neighbour face, like a player bridging.
  async function placeFloor(cell) {
    if (solid(cell)) return true
    const b0 = bot.blockAt(cell)
    if (b0 && LIQUID.has(b0.name)) return false
    const item = bot.inventory.items().find((i) => SCAFFOLD.includes(i.name))
    if (!item) return false
    // prefer the face below (top face of the block under the gap), then the sides, then above
    for (const f of [
      new Vec3(0, 1, 0),
      new Vec3(1, 0, 0),
      new Vec3(-1, 0, 0),
      new Vec3(0, 0, 1),
      new Vec3(0, 0, -1),
      new Vec3(0, -1, 0)
    ]) {
      const ref = cell.minus(f)
      if (!solid(ref)) continue
      if (ref.offset(0.5, 0.5, 0.5).distanceTo(bot.entity.position.offset(0, 1.6, 0)) > 5) continue
      try {
        if (bot.heldItem?.name !== item.name) await bot.equip(item, 'hand')
        await bot.placeBlock(bot.blockAt(ref), f)
      } catch (e) {
        /* placeBlock can time out waiting for the update even when it worked */
      }
      for (let i = 0; i < 6 && !solid(cell); i++) await sleep(100)
      if (solid(cell)) {
        stats.placed = (stats.placed || 0) + 1
        ;(globalThis.myBlocks = globalThis.myBlocks || new Set()).add(cell.toString())
        return true
      }
    }
    return false
  }

  const raceGoto = (goal, ms) => gotoWithTimeout(bot, goal, ms)
  async function stepInto(cell) {
    // the cells are clear; a 1-block A* is trivial and handles jump/step physics
    await raceGoto(new goals.GoalBlock(cell.x, cell.y, cell.z), 6000)
  }

  // Local detour only: A* to a point <= 5 blocks ahead (cheap), never across the whole map.
  async function fallback(target, reach) {
    stats.fallbacks++
    const p = bot.entity.position
    const d = target.minus(p)
    const dist = Math.sqrt(d.x * d.x + d.y * d.y + d.z * d.z)
    const wp = dist <= 5 ? target : p.plus(d.scaled(5 / dist)).floored()
    try {
      await raceGoto(new goals.GoalNear(wp.x, wp.y, wp.z, dist <= 5 ? Math.max(reach, 1) : 2), 12000)
      return true
    } catch {
      return false
    }
  }

  // cells that must be clear to move feet -> next (1x2 body; staircases up/down)
  function cellsFor(feet, next) {
    const hx = next.x - feet.x
    const hz = next.z - feet.z
    const dy = next.y - feet.y
    return dy > 0
      ? [feet.offset(0, 2, 0), next, next.offset(0, 1, 0)]
      : dy < 0
        ? [feet.offset(hx, 1, hz), feet.offset(hx, 0, hz), next]
        : [next, next.offset(0, 1, 0)]
  }
  // one move: bridge the floor if needed, dig the cells, walk in. Returns { ok } or { ok:false, why, bad }
  async function stepTo(feet, next) {
    const clear = cellsFor(feet, next)
    const floor = next.offset(0, -1, 0)
    if (clear.some((c) => exposesLiquid(c, clear)) || LIQUID.has(bot.blockAt(floor)?.name))
      return { ok: false, why: 'liquid near ' + next, bad: next }
    if (!solid(floor) && !clear.some((c) => c.equals(floor))) {
      if (!(await placeFloor(floor)))
        return { ok: false, why: `can't bridge ${floor} (${bot.blockAt(floor)?.name})`, bad: next }
    }
    lastWhy = ''
    for (const c of clear) {
      if (!(await digCell(c))) return { ok: false, why: `dig ${c}: ${lastWhy || bot.blockAt(c)?.name}`, bad: c }
    }
    try {
      await stepInto(next)
    } catch (e) {
      return { ok: false, why: 'step into ' + next + ': ' + String(e?.message || e).slice(0, 40), bad: null }
    }
    return { ok: true }
  }
  // Local detour planner: A* over feet cells in a small box (no world-wide search), digging allowed only where
  // digCell would dig. Returns a list of feet cells that gets meaningfully closer to the target, or null.
  const key = (p) => p.x + ',' + p.y + ',' + p.z
  function digClass(p) {
    // -1 blocked, 0 open, 1 needs digging
    const b = bot.blockAt(p)
    if (!b || LIQUID.has(b.name)) return -1
    if (AIR.has(b.name) || b.boundingBox === 'empty') return 0
    return refusal(p, b) ? -1 : 1
  }
  function plan(from, target, reach, avoid, { R = 8, H = 6, maxNodes = 5000 } = {}) {
    const h = (p) =>
      Math.max(0, Math.abs(target.x - p.x) + Math.abs(target.y - p.y) + Math.abs(target.z - p.z) - reach)
    const canScaffold = bot.inventory.items().some((i) => SCAFFOLD.includes(i.name))
    const memo = new Map()
    const cls = (p) => {
      const k = key(p)
      if (avoid.has(k)) return -1
      if (!memo.has(k)) memo.set(k, digClass(p))
      return memo.get(k)
    }
    const open = [{ p: from, g: 0, f: h(from) }]
    const came = new Map([[key(from), null]])
    const gs = new Map([[key(from), 0]])
    let best = { p: from, h: h(from) }
    let n = 0
    while (open.length && n++ < maxNodes) {
      let bi = 0
      for (let i = 1; i < open.length; i++) if (open[i].f < open[bi].f) bi = i
      const cur = open.splice(bi, 1)[0]
      if (cur.g > gs.get(key(cur.p))) continue
      const hc = h(cur.p)
      if (hc < best.h) best = { p: cur.p, h: hc }
      if (hc === 0) break
      for (const [hx, hz] of [
        [1, 0],
        [-1, 0],
        [0, 1],
        [0, -1]
      ]) {
        for (const dy of [0, 1, -1]) {
          const nx = cur.p.offset(hx, dy, hz)
          if (Math.abs(nx.x - from.x) > R || Math.abs(nx.z - from.z) > R || Math.abs(nx.y - from.y) > H) continue
          const cells = cellsFor(cur.p, nx)
          let digs = 0
          let bad = false
          for (const c of cells) {
            const v = cls(c)
            if (v < 0) {
              bad = true
              break
            }
            digs += v
          }
          if (bad || cells.some((c) => cls(c) === 1 && exposesLiquid(c, cells))) continue
          const fl = bot.blockAt(nx.offset(0, -1, 0))
          if (!fl || LIQUID.has(fl.name)) continue
          let bridge = 0
          if (fl.boundingBox !== 'block') {
            if (!canScaffold || !AIR.has(fl.name)) continue
            bridge = 4
          }
          const g = cur.g + 1 + digs * 1.5 + bridge + (dy ? 0.3 : 0)
          const k = key(nx)
          if (gs.has(k) && gs.get(k) <= g) continue
          gs.set(k, g)
          came.set(k, cur.p)
          open.push({ p: nx, g, f: g + h(nx) * 1.2 })
        }
      }
    }
    if (best.h !== 0 && best.h > h(from) - 3) return null // nothing in the box gets us meaningfully closer
    const path = []
    for (let p = best.p; p && !p.equals(from); p = came.get(key(p))) path.unshift(p)
    return path
  }

  // Tunnel (1x2, staircase for height) until the feet cell is within `reach` (block distance) of target.
  // Straight line by default; when something blocks it (a build, liquid, a gap we can't bridge) plan a local detour.
  async function tunnelTo(target, { reach = 1, maxSteps = 200, shouldStop = () => false, onStep = null } = {}) {
    const t0 = Date.now()
    let axisToggle = 0
    let why = ''
    let fails = 0
    let replans = 0
    const avoid = new Set()
    let route = []
    const giveUp = (w) => {
      stats.ms += Date.now() - t0
      T.lastFail = w
      log(`[tunnel] gave up toward ${target}: ${w} (at ${bot.entity.position.floored()})`)
      return false
    }
    for (let i = 0; i < maxSteps; i++) {
      if (shouldStop() || globalThis.abortTunnel) {
        T.lastFail = 'aborted'
        return false
      }
      const feet = bot.entity.position.floored()
      const d = target.minus(feet)
      if (Math.max(Math.abs(d.x), Math.abs(d.z), Math.abs(d.y)) <= reach) {
        stats.ms += Date.now() - t0
        return true
      }
      let next = null
      if (route.length) {
        next = route.shift()
        if (Math.abs(next.x - feet.x) + Math.abs(next.z - feet.z) !== 1 || Math.abs(next.y - feet.y) > 1) {
          route = []
          next = null
        } // drifted off the route
      }
      if (!next) {
        // greedy straight line: larger horizontal axis first, staircase toward the target height
        let hx = 0
        let hz = 0
        if (Math.abs(d.x) >= Math.abs(d.z) && d.x !== 0) hx = Math.sign(d.x)
        else if (d.z !== 0) hz = Math.sign(d.z)
        else {
          if (axisToggle++ % 2) hx = 1
          else hz = 1
        } // spiral for pure vertical
        next = feet.offset(hx, Math.sign(d.y), hz)
        if (cellsFor(feet, next).some((c) => avoid.has(key(c))) || avoid.has(key(next))) next = null // known-bad: plan instead
      }
      let r = next ? await stepTo(feet, next) : { ok: false, why: why || 'straight line blocked', bad: null }
      if (r.ok) {
        stats.steps++
        fails = 0
        if (onStep) await onStep()
        if (stats.steps % 8 === 0 && bot.inventory.emptySlotCount() < 6)
          await globalThis.G?.sweep?.().catch(() => {})
        continue
      }
      why = r.why
      if (r.bad) avoid.add(key(r.bad))
      else if (next && ++fails > 1) avoid.add(key(next))
      if (++replans > 15) return giveUp(`too many detours; last problem: ${why}`)
      const fromNow = bot.entity.position.floored()
      route = plan(fromNow, target, reach, avoid) || []
      if (route.length) {
        stats.detours = (stats.detours || 0) + 1
        log(`[tunnel] blocked (${why}) -> detour of ${route.length} steps`)
        continue
      }
      // no dig-able detour in the box: last resort, walk through existing caves with the local pathfinder
      if (!(await fallback(target, reach))) return giveUp(`${why}; no detour found`)
      if (bot.entity.position.floored().equals(fromNow) && ++fails > 3) return giveUp(`${why}; stuck`)
    }
    return giveUp(`max steps (${maxSteps}); last problem: ${why || 'none'}`)
  }

  // Pick up item drops within r blocks (they are normally in cells adjacent to us).
  async function collectDrops(r = 4) {
    for (let k = 0; k < 8; k++) {
      await sleep(200)
      const d = Object.values(bot.entities)
        .filter((e) => e.name === 'item' && e.position.distanceTo(bot.entity.position) < r)
        .sort((a, b) => a.position.distanceTo(bot.entity.position) - b.position.distanceTo(bot.entity.position))[0]
      if (!d) return
      const c = d.position.floored()
      if (!isAir(c)) await digCell(c)
      try {
        await raceGoto(new goals.GoalBlock(c.x, c.y, c.z), 5000)
      } catch {}
    }
  }

  // Ores touching our feet/head cells (drops land next to us).
  function adjacentOres(ids) {
    const feet = bot.entity.position.floored()
    const out = []
    for (const base of [feet, feet.offset(0, 1, 0)]) {
      for (const f of FACES) {
        const q = base.plus(f)
        const b = bot.blockAt(q)
        if (b && ids.includes(b.type) && !out.some((o) => o.equals(q))) out.push(q)
      }
    }
    return out
  }

  // Mine a connected vein starting from `start`: tunnel next to each ore, dig it, step into it, repeat.
  async function mineVein(start, ids, { shouldStop = () => false, maxOres = 32 } = {}) {
    const todo = [start]
    const done = new Set()
    let n = 0
    while (todo.length && n < maxOres && !shouldStop()) {
      const p = todo.shift()
      if (done.has(p.toString())) continue
      done.add(p.toString())
      if (!ids.includes(bot.blockAt(p)?.type)) continue
      if (!(await tunnelTo(p, { reach: 1, shouldStop }))) continue
      for (const q of [p, ...adjacentOres(ids)]) {
        const b = bot.blockAt(q)
        if (!b || !ids.includes(b.type) || exposesLiquid(q, [q])) continue
        if (q.distanceTo(bot.entity.position.offset(0, 1.6, 0)) > 4.4) continue
        const tool = bestTool(b)
        if (tool) await bot.equip(tool, 'hand')
        try {
          await bot.dig(b, true)
          n++
          done.add(q.toString())
        } catch {}
        // queue its ore neighbours (veins are connected)
        for (const f of FACES) {
          const r = q.plus(f)
          if (ids.includes(bot.blockAt(r)?.type) && !done.has(r.toString())) todo.push(r)
        }
      }
      await collectDrops(4)
    }
    return n
  }

  // climb to a surface target without ever tunnelling up through the farm: first slide out sideways at the
  // current depth if we're under the farm footprint, then climb outside it.
  async function ascendTo(target, opts = {}) {
    const fb = globalThis.F?.load?.()
    const p = bot.entity.position.floored()
    if (fb && p.y < fb.G - 2) {
      const pad = 3
      const inX = p.x >= fb.x0 - pad && p.x <= fb.x0 + fb.size + pad - 1
      const inZ = p.z >= fb.z0 - pad && p.z <= fb.z0 + fb.size + pad - 1
      if (inX && inZ) {
        // nearest edge of the padded footprint, toward the target
        const exits = [
          new Vec3(fb.x0 - pad - 1, p.y, p.z),
          new Vec3(fb.x0 + fb.size + pad, p.y, p.z),
          new Vec3(p.x, p.y, fb.z0 - pad - 1),
          new Vec3(p.x, p.y, fb.z0 + fb.size + pad)
        ]
        exits.sort(
          (a, b) => a.distanceTo(p) + a.distanceTo(target) * 0.5 - (b.distanceTo(p) + b.distanceTo(target) * 0.5)
        )
        log(`[tunnel] under the farm: sliding out to ${exits[0]} before climbing`)
        await tunnelTo(exits[0], { reach: 1, maxSteps: 40, shouldStop: opts.shouldStop })
      }
    }
    return tunnelTo(target, {
      reach: opts.reach ?? 3,
      maxSteps: opts.maxSteps ?? 250,
      shouldStop: opts.shouldStop
    })
  }
  globalThis.T = {
    tunnelTo,
    plan,
    stepTo,
    refusal,
    ascendTo,
    mineVein,
    collectDrops,
    adjacentOres,
    digCell,
    placeFloor,
    isNatural,
    stats
  }
  return Object.keys(globalThis.T)
}
