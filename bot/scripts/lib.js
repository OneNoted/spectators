// bot.craft() silently fails for 3x3 recipes on 26.3, so craftGrid() places items with clicks.
const { countItems, gotoWithTimeout } = require('./primitives')

/** Install L, the crafting and equipment API. craftGrid returns the number of completed crafts, chopLogs the number of logs collected. */
module.exports = (bot, mcData, log) => {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
  const { goals } = require('mineflayer-pathfinder')
  const { Vec3 } = require('vec3')
  const count = (name) => countItems(bot.inventory.items(), name)

  // Grid slots 1..9 (row-major) in a crafting table window; 0 is the result.
  const RECIPES = {
    wooden_pickaxe: { PLANKS: [1, 2, 3], stick: [5, 8] },
    stone_pickaxe: { STONE: [1, 2, 3], stick: [5, 8] },
    diamond_axe: { diamond: [1, 2, 4], stick: [5, 8] },
    diamond_pickaxe: { diamond: [1, 2, 3], stick: [5, 8] },
    iron_pickaxe: { iron_ingot: [1, 2, 3], stick: [5, 8] },
    // redstone kit (sugar-cane farm)
    piston: { PLANKS: [1, 2, 3], cobblestone: [4, 6, 7, 9], iron_ingot: [5], redstone: [8] },
    repeater: { redstone_torch: [4, 6], redstone: [5], stone: [7, 8, 9] },
    redstone_torch: { redstone: [2], stick: [5] },
    hopper: { iron_ingot: [1, 3, 4, 6, 8], chest: [5] },
    bucket: { iron_ingot: [4, 6, 8] },
    diamond_helmet: { diamond: [1, 2, 3, 4, 6] },
    diamond_chestplate: { diamond: [1, 3, 4, 5, 6, 7, 8, 9] },
    diamond_leggings: { diamond: [1, 2, 3, 4, 6, 7, 9] },
    diamond_boots: { diamond: [4, 6, 7, 9] },
    diamond_sword: { diamond: [2, 5], stick: [8] },
    chest: { PLANKS: [1, 2, 3, 4, 6, 7, 8, 9] },
    bread: { wheat: [4, 5, 6] },
    oak_fence: { oak_planks: [1, 3, 4, 6], stick: [2, 5] },
    oak_fence_gate: { stick: [1, 3, 4, 6], oak_planks: [2, 5] },
    furnace: { cobblestone: [1, 2, 3, 4, 6, 7, 8, 9] }
  }

  async function findOrPlaceTable() {
    const id = mcData.blocksByName.crafting_table.id
    let t = bot.findBlock({ matching: id, maxDistance: 5 })
    if (t) return t
    if (!count('crafting_table')) {
      const planks = bot.inventory.items().find((i) => /_planks$/.test(i.name))
      if (!planks || planks.count < 4) throw new Error('need 4 planks for a crafting table')
      await bot.craft(
        bot.recipesFor(id === undefined ? 0 : mcData.itemsByName.crafting_table.id, null, 1, null)[0],
        1,
        null
      ) // 2x2 works
      await sleep(600)
    }
    await placeClear('crafting_table')
    for (let i = 0; i < 10 && !t; i++) {
      await sleep(300)
      t = bot.findBlock({ matching: id, maxDistance: 5 })
    }
    if (!t) throw new Error('could not place crafting table')
    return t
  }

  // Place a block on a free spot near the bot that does not overlap the bot's hitbox.
  async function placeClear(itemName) {
    const me = bot.entity.position
    const overlaps = (p) =>
      p.x < me.x + 0.3 &&
      p.x + 1 > me.x - 0.3 &&
      p.z < me.z + 0.3 &&
      p.z + 1 > me.z - 0.3 &&
      p.y < me.y + 1.8 &&
      p.y + 1 > me.y
    const base = me.floored()
    for (let r = 1; r <= 3; r++) {
      for (let dx = -r; dx <= r; dx++) {
        for (let dz = -r; dz <= r; dz++) {
          for (const dy of [0, 1, -1]) {
            const p = base.offset(dx, dy, dz)
            const b = bot.blockAt(p)
            const g = bot.blockAt(p.offset(0, -1, 0))
            if (
              b &&
              ['air', 'cave_air', 'short_grass', 'tall_grass'].includes(b.name) &&
              g &&
              g.boundingBox === 'block' &&
              !overlaps(p) &&
              p.offset(0.5, 0.5, 0.5).distanceTo(me.offset(0, 1.6, 0)) < 4
            ) {
              const item = bot.inventory.items().find((i) => i.name === itemName)
              await bot.equip(item, 'hand')
              try {
                await bot.placeBlock(g, new Vec3(0, 1, 0))
              } catch (e) {
                /* server may confirm late */
              }
              await sleep(600)
              if (bot.blockAt(p).name === itemName) return bot.blockAt(p)
            }
          }
        }
      }
    }
    throw new Error('no free spot to place ' + itemName)
  }

  function matchesIngredient(name, ingredient) {
    if (ingredient === 'PLANKS') return name.endsWith('_planks')
    if (ingredient === 'STONE') return /^(cobblestone|cobbled_deepslate|blackstone)$/.test(name)
    return name === ingredient
  }
  async function craftGrid(name, times = 1, station = null) {
    const recipe = RECIPES[name]
    if (!recipe) throw new Error('no grid recipe for ' + name)
    const table = station || (await findOrPlaceTable())
    const w = await bot.openBlock(table)
    await sleep(600)
    let made = 0
    try {
      for (let t = 0; t < times; t++) {
        for (const [ingr, slots] of Object.entries(recipe)) {
          await bot.withHand(async () => {
            const src = w.slots.findIndex(
              (s, i) => i >= 10 && s && matchesIngredient(s.name, ingr) && s.count >= slots.length
            )
            if (src < 0) throw new Error(`not enough ${ingr} for ${name}`)
            await bot.clickWindow(src, 0, 0)
            for (const s of slots) await bot.clickWindow(s, 1, 0)
            await bot.clickWindow(src, 0, 0)
          })
        }
        await sleep(600)
        if (w.slots[0]?.name !== name) throw new Error(`grid did not produce ${name} (got ${w.slots[0]?.name})`)
        await bot.clickWindow(0, 0, 1) // shift-click result into inventory
        await sleep(500)
        made++
      }
    } finally {
      // return anything left in the grid
      for (let s = 1; s <= 9; s++)
        if (w.slots[s]) {
          try {
            await bot.clickWindow(s, 0, 1)
          } catch {}
        }
      bot.closeWindow(w)
      await sleep(600)
    }
    log(`craftGrid: made ${made} ${name}`)
    return made
  }

  async function wearDiamondArmor() {
    const slots = {
      diamond_helmet: 'head',
      diamond_chestplate: 'torso',
      diamond_leggings: 'legs',
      diamond_boots: 'feet'
    }
    const worn = []
    for (const [name, dest] of Object.entries(slots)) {
      const it = bot.inventory.items().find((i) => i.name === name)
      if (!it) continue
      try {
        await bot.equip(it, dest)
        worn.push(name)
      } catch (e) {
        log(`wear ${name} failed: ${e.message}`)
      }
      await sleep(300)
    }
    return { worn, armorSlots: [5, 6, 7, 8].map((i) => bot.inventory.slots[i]?.name || null) }
  }

  async function chopLogs(n, max = 48) {
    const logIds = Object.keys(mcData.blocksByName)
      .filter((x) => /_log$/.test(x) && !/stripped/.test(x))
      .map((x) => mcData.blocksByName[x].id)
    const start = count(/_log$/)
    const have = () => count(/_log$/) - start
    const skip = new Set()
    // A real tree: a log column that ends in leaves within 3 blocks above, with no built blocks nearby.
    const BUILT =
      /planks|glass|door|fence|stairs|slab|wool|brick|cobblestone|concrete|terracotta|lantern|torch|chest|barrel|crafting|furnace|bed|carpet|shelf|trapdoor|sign|stripped|_wall$|lever|button|pane|rail|ladder|bookshelf|cocoa/
    const isTreeLog = (q) => {
      let top = q.clone()
      while (logIds.includes(bot.blockAt(top.offset(0, 1, 0))?.type)) top = top.offset(0, 1, 0)
      let leafy = false
      for (let dy = 1; dy <= 3 && !leafy; dy++)
        for (const [dx, dz] of [
          [0, 0],
          [1, 0],
          [-1, 0],
          [0, 1],
          [0, -1]
        ])
          if (/_leaves$/.test(bot.blockAt(top.offset(dx, dy, dz))?.name || '')) leafy = true
      if (!leafy) return false
      for (let dx = -4; dx <= 4; dx++)
        for (let dy = -3; dy <= 3; dy++)
          for (let dz = -4; dz <= 4; dz++)
            if (BUILT.test(bot.blockAt(q.offset(dx, dy, dz))?.name || '')) return false
      return true
    }
    while (have() < n) {
      const p = bot
        .findBlocks({ matching: logIds, maxDistance: max, count: 80 })
        .find((q) => !skip.has(q.toString()) && isTreeLog(q))
      if (!p) break
      try {
        await gotoWithTimeout(bot, new goals.GoalNear(p.x, p.y, p.z, 2))
        const axe =
          bot.inventory.items().find((i) => i.name === 'diamond_axe') ||
          bot.inventory.items().find((i) => /_axe$/.test(i.name))
        if (axe) await bot.equip(axe, 'hand')
        await bot.dig(bot.blockAt(p), true)
        await sleep(300)
        const drop = Object.values(bot.entities).find((e) => e.name === 'item' && e.position.distanceTo(p) < 4)
        if (drop) {
          try {
            await gotoWithTimeout(bot, new goals.GoalNear(drop.position.x, drop.position.y, drop.position.z, 0.5))
          } catch {}
        }
      } catch (e) {
        skip.add(p.toString())
      }
    }
    return have()
  }

  globalThis.L = { craftGrid, findOrPlaceTable, placeClear, wearDiamondArmor, chopLogs, count, RECIPES }
  return Object.keys(globalThis.L)
}
