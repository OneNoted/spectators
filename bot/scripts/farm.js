const fs = require('fs')
const path = require('path')
const { countItems, gotoWithTimeout } = require('./primitives')

/** Install F, the farming API. load/save manage the layout, tick harvests and replants once, and start/stop control the background timer. */
module.exports = (bot, mcData, log) => {
  const { goals } = require('mineflayer-pathfinder')
  const { Vec3 } = require('vec3')
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
  const note = (m) => log('[farm] ' + m)
  const FILE = path.join(__dirname, '..', 'farm.json')
  const count = (name) => countItems(bot.inventory.items(), name)
  const item = (n) => bot.inventory.items().find((i) => i.name === n)
  const reachable = (p) => p.offset(0.5, 0.5, 0.5).distanceTo(bot.entity.position.offset(0, 1.6, 0)) <= 4.2
  // hard timeout: pathfinder.goto sometimes never settles after stop(); race it so callers always get an answer
  async function go(p, r = 2, ms = 20000) {
    if (bot.entity.position.distanceTo(new Vec3(p.x, p.y, p.z)) <= r + 0.5) return true
    try {
      await gotoWithTimeout(bot, new goals.GoalNear(p.x, p.y, p.z, r), ms)
      return true
    } catch {
      return false
    }
  }
  async function near(p) {
    if (!reachable(p)) await go(p, 2.5)
  }
  async function pickup(center, r = 5) {
    for (let k = 0; k < 10; k++) {
      await sleep(150)
      const d = Object.values(bot.entities)
        .filter((e) => e.name === 'item' && e.position.distanceTo(center || bot.entity.position) < r)
        .sort((a, b) => a.position.distanceTo(bot.entity.position) - b.position.distanceTo(bot.entity.position))[0]
      if (!d) return
      await go(d.position, 0.5, 4000)
    }
  }
  // use an item on a block face (hoe, seeds, buckets): right-click
  async function useOn(block, face = new Vec3(0, 1, 0)) {
    await bot.lookAt(block.position.offset(0.5 + face.x * 0.5, 0.5 + face.y * 0.5, 0.5 + face.z * 0.5), true)
    await bot.activateBlock(block, face)
    await sleep(120)
  }

  // ---- seeds: break grass until we have n wheat seeds (cap by time) ----
  async function collectSeeds(n, ms = 240000) {
    const t0 = Date.now()
    const skip = new Set()
    while (count('wheat_seeds') < n && Date.now() - t0 < ms) {
      const g = bot
        .findBlocks({
          matching: (b) => ['short_grass', 'tall_grass', 'fern'].includes(b.name),
          maxDistance: 32,
          count: 60
        })
        .filter((p) => !skip.has(p.toString()))
        .sort((a, b) => a.distanceTo(bot.entity.position) - b.distanceTo(bot.entity.position))[0]
      if (!g) break
      skip.add(g.toString())
      await near(g)
      try {
        await bot.dig(bot.blockAt(g), true)
      } catch {}
      if (Object.values(bot.entities).some((e) => e.name === 'item' && e.position.distanceTo(g) < 2))
        await pickup(g, 3)
    }
    return count('wheat_seeds')
  }

  // ---- water ----
  async function fillBucket() {
    if (item('water_bucket')) return true
    // surface water only: a source with open air above, near our own height (never chase cave water)
    const me = bot.entity.position
    const srcPos = bot
      .findBlocks({ matching: (b) => b.name === 'water' && b.metadata === 0, maxDistance: 80, count: 300 })
      .filter((p) => Math.abs(p.y - me.y) <= 6 && bot.blockAt(p.offset(0, 1, 0))?.name === 'air')
      .filter((p) => {
        for (let y = p.y + 1; y <= p.y + 3; y++)
          if (bot.blockAt(new Vec3(p.x, y, p.z))?.boundingBox === 'block') return false
        return true
      })
      .sort((a, b) => a.distanceTo(me) - b.distanceTo(me))[0]
    const src = srcPos && bot.blockAt(srcPos)
    if (!src) return false
    await go(src.position, 2.5, 40000)
    await bot.equip(item('bucket'), 'hand')
    await bot.lookAt(src.position.offset(0.5, 0.9, 0.5), true)
    bot.activateItem()
    await sleep(400)
    bot.deactivateItem()
    await sleep(400)
    return !!item('water_bucket')
  }

  // ---- site: flat grass (size x size incl. border), open sky, no builds within 4 ----
  const BUILT =
    /planks|fence|wall|glass|door|stairs|slab|cobblestone|brick|torch|lantern|chest|bed|portal|obsidian|farmland|wheat|crafting|furnace|hay|carpet|wool/
  function findSite(size = 11, from = bot.basePosition, maxR = 48) {
    const topY = (x, z, hint) => {
      for (let y = hint + 8; y > hint - 8; y--) {
        const b = bot.blockAt(new Vec3(x, y, z))
        if (b && b.boundingBox === 'block') return b.name === 'grass_block' ? y : null
      }
      return null
    }
    for (let r = 4; r <= maxR; r += 2) {
      for (let a = 0; a < 16; a++) {
        const x0 = from.x + Math.round(Math.cos((a / 16) * 2 * Math.PI) * r)
        const z0 = from.z + Math.round(Math.sin((a / 16) * 2 * Math.PI) * r)
        const G = topY(x0, z0, from.y)
        if (G === null) continue
        let ok = true
        for (let x = x0; x < x0 + size && ok; x++)
          for (let z = z0; z < z0 + size && ok; z++) {
            if (topY(x, z, G) !== G) {
              ok = false
              break
            }
            for (let y = G + 1; y <= G + 3; y++) {
              const b = bot.blockAt(new Vec3(x, y, z))
              if (b && b.boundingBox === 'block') {
                ok = false
                break
              }
            }
          }
        for (let x = x0 - 4; x < x0 + size + 4 && ok; x += 2)
          for (let z = z0 - 4; z < z0 + size + 4 && ok; z += 2)
            for (let y = G - 2; y <= G + 4 && ok; y++)
              if (BUILT.test(bot.blockAt(new Vec3(x, y, z))?.name || '')) ok = false
        if (ok) return { x0, z0, G, size }
      }
    }
    return null
  }

  // ---- layout helpers ----
  const cells = (f) => {
    const out = []
    for (let x = f.x0 + 1; x < f.x0 + f.size - 1; x++)
      for (let z = f.z0 + 1; z < f.z0 + f.size - 1; z++) out.push(new Vec3(x, f.G, z))
    return out
  }
  const center = (f) => new Vec3(f.x0 + (f.size >> 1), f.G, f.z0 + (f.size >> 1))
  const isMelonRow = (f, p) => p.z === f.z0 + 1 // first inner row: melon stems (fruit grows onto the border-adjacent... kept simple)
  const border = (f) => {
    const out = []
    for (let x = f.x0; x < f.x0 + f.size; x++)
      for (let z = f.z0; z < f.z0 + f.size; z++)
        if (x === f.x0 || z === f.z0 || x === f.x0 + f.size - 1 || z === f.z0 + f.size - 1)
          out.push(new Vec3(x, f.G + 1, z))
    return out
  }

  async function placeOn(cell, name) {
    // put `name` into empty `cell`, resting on the block below
    const b = bot.blockAt(cell)
    if (b && b.boundingBox === 'block') return true
    if (b && b.name !== 'air') {
      try {
        await bot.dig(b, true)
      } catch {}
    } // grass/flowers in the way
    await near(cell)
    await bot.equip(item(name), 'hand')
    try {
      await bot.placeBlock(bot.blockAt(cell.offset(0, -1, 0)), new Vec3(0, 1, 0))
    } catch {}
    for (let i = 0; i < 8 && bot.blockAt(cell)?.boundingBox !== 'block'; i++) await sleep(60)
    return bot.blockAt(cell)?.boundingBox === 'block'
  }

  function save(f) {
    fs.writeFileSync(FILE, JSON.stringify(f, null, 1))
  }
  function load() {
    try {
      return JSON.parse(fs.readFileSync(FILE, 'utf8'))
    } catch (err) {
      return err.code === 'ENOENT' ? bot.settingsConfig.world.farm : null
    }
  }

  // ---- the farmer: harvest ripe crops, replant, store, bake bread ----
  globalThis.F?.stop?.() // retire the previous farmer on a hot reload
  let timer = null
  let running = false
  async function tick() {
    const f = load()
    if (!f || running || globalThis.farmPaused) return
    if (!bot.entity || bot._client.ended) return
    running = true
    try {
      const wheatId = mcData.blocksByName.wheat.id
      const ripe = cells(f)
        .map((c) => c.offset(0, 1, 0))
        .filter((p) => {
          const b = bot.blockAt(p)
          return b && b.type === wheatId && Number(b.getProperties().age) === 7
        })
      const melons = bot
        .findBlocks({ matching: [mcData.blocksByName.melon.id], maxDistance: 16, count: 40, point: center(f) })
        .filter((p) => p.x >= f.x0 && p.x < f.x0 + f.size && p.z >= f.z0 && p.z < f.z0 + f.size)
      if (ripe.length || melons.length) note(`harvest: ${ripe.length} wheat, ${melons.length} melons`)
      for (const p of [...ripe, ...melons]) {
        await near(p)
        try {
          await bot.dig(bot.blockAt(p), true)
        } catch {}
        if (
          bot.blockAt(p.offset(0, -1, 0))?.name === 'farmland' &&
          item('wheat_seeds') &&
          !melons.some((m) => m.equals(p))
        ) {
          await bot.equip(item('wheat_seeds'), 'hand')
          await useOn(bot.blockAt(p.offset(0, -1, 0)))
        }
      }
      if (ripe.length || melons.length) await pickup(center(f), 8)
      // re-till cells that reverted to dirt/grass (trampled), then replant any empty farmland
      const hoe = item('diamond_hoe') || item('stone_hoe')
      for (const c of cells(f)) {
        const b = bot.blockAt(c)
        if (hoe && b && /^(dirt|grass_block)$/.test(b.name) && bot.blockAt(c.offset(0, 1, 0))?.name === 'air') {
          await near(c)
          await bot.equip(hoe, 'hand')
          await useOn(b)
        }
      }
      for (const c of cells(f)) {
        const fl = bot.blockAt(c)
        const above = bot.blockAt(c.offset(0, 1, 0))
        if (fl?.name === 'farmland' && above?.name === 'air' && item('wheat_seeds') && !isMelonRow(f, c)) {
          await near(c)
          await bot.equip(item('wheat_seeds'), 'hand')
          await useOn(fl)
        }
      }
      // bread for the bot (keep 8)
      while (count('wheat') >= 3 && count('bread') < 8) {
        try {
          await L.craftGrid('bread', 1)
        } catch {
          break
        }
      }
      // store surplus in the chest
      if (f.chest && (count('wheat') > 0 || count('wheat_seeds') > 40 || count('melon_slice') > 32)) {
        const cb = bot.blockAt(new Vec3(f.chest.x, f.chest.y, f.chest.z))
        if (cb && /chest/.test(cb.name)) {
          await near(cb.position)
          const w = await bot.openContainer(cb)
          try {
            for (const [n, keep] of [
              ['wheat', 0],
              ['wheat_seeds', 32],
              ['melon_slice', 16]
            ]) {
              const extra = count(n) - keep
              if (extra > 0) {
                try {
                  await w.deposit(mcData.itemsByName[n].id, null, extra)
                } catch {}
              }
            }
          } finally {
            w.close()
          }
        }
      }
      // stay near the farm so its chunks keep ticking
      if (bot.entity.position.distanceTo(center(f)) > 12)
        await go(center(f).offset(0, 1, -((f.size >> 1) + 2)), 2, 30000)
    } catch (e) {
      note('tick error: ' + e.message)
    } finally {
      running = false
    }
  }
  // the background farmer must never fight a running job for the pathfinder/digging (it aborted spawner digs); jobs call F.tick() themselves
  const jobBusy = () => globalThis.job && !globalThis.job.done
  function start(everyMs = 45000) {
    stop()
    timer = setInterval(() => {
      if (!jobBusy()) tick().catch(() => {})
    }, everyMs)
    note('farmer loop started')
    if (!jobBusy()) tick().catch(() => {})
  }
  function stop() {
    if (timer) clearInterval(timer)
    timer = null
  }

  globalThis.F = {
    collectSeeds,
    fillBucket,
    findSite,
    cells,
    center,
    border,
    placeOn,
    useOn,
    pickup,
    go,
    near,
    save,
    load,
    tick,
    start,
    stop,
    isMelonRow,
    count,
    item
  }
  // auto-start if a farm exists
  if (load()) start()
  return Object.keys(globalThis.F)
}
