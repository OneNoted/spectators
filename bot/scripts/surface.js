// Surface jobs. Hot-load like tunnel.js; exposes globalThis.S.
const { countItems, gotoWithTimeout } = require('./primitives')

/** Install S for above-ground work. go returns whether the goal was reached. Pickup, cane, leather and chest helpers await completion. */
module.exports = (bot, mcData, log) => {
  const { goals } = require('mineflayer-pathfinder')
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
  const count = (name) => countItems(bot.inventory.items(), name)
  const note = (m) => log('[surface] ' + m)
  async function go(p, r = 1.5, ms = 30000) {
    try {
      await gotoWithTimeout(bot, new goals.GoalNear(p.x, p.y, p.z, r), ms)
      return true
    } catch {
      return false
    }
  }
  async function pickup(r = 6) {
    for (let k = 0; k < 8; k++) {
      await sleep(250)
      const d = Object.values(bot.entities)
        .filter((e) => e.name === 'item' && e.position.distanceTo(bot.entity.position) < r)
        .sort((a, b) => a.position.distanceTo(bot.entity.position) - b.position.distanceTo(bot.entity.position))[0]
      if (!d) return
      await go(d.position, 0.6, 6000)
    }
  }

  // Break sugar cane above the bottom block so it regrows.
  async function harvestCane(want = 18, max = 64) {
    const id = mcData.blocksByName.sugar_cane.id
    const skip = new Set()
    while (count('sugar_cane') < want) {
      const p = bot
        .findBlocks({ matching: id, maxDistance: max, count: 200 })
        .filter((q) => bot.blockAt(q.offset(0, -1, 0))?.type === id && !skip.has(q.toString()))
        .sort((a, b) => a.distanceTo(bot.entity.position) - b.distanceTo(bot.entity.position))[0]
      if (!p) {
        note('no more harvestable sugar cane in range')
        break
      }
      if (!(await go(p, 2.5))) {
        skip.add(p.toString())
        continue
      }
      try {
        await bot.dig(bot.blockAt(p), true)
      } catch {
        skip.add(p.toString())
      }
      await pickup(5)
    }
    return count('sugar_cane')
  }

  async function getLeather(want = 6, max = 64) {
    const fails = new Set()
    while (count('leather') < want) {
      // never touch animals that look kept: near built blocks or in a pit/enclosure
      const BUILT =
        /planks|fence|wall|glass|door|stairs|slab|cobblestone|brick|torch|lantern|chest|hay_block|carpet|wool/
      const kept = (e) => {
        const c = e.position.floored()
        for (let dx = -16; dx <= 16; dx += 2)
          for (let dy = -4; dy <= 4; dy++)
            for (let dz = -16; dz <= 16; dz += 2)
              if (BUILT.test(bot.blockAt(c.offset(dx, dy, dz))?.name || '')) return true
        // pit: solid walls 2 high on all four sides within 3 blocks
        const walled = [
          [1, 0],
          [-1, 0],
          [0, 1],
          [0, -1]
        ].every(([x, z]) => {
          for (let k = 1; k <= 3; k++) {
            const q = c.offset(x * k, 1, z * k)
            if (bot.blockAt(q)?.boundingBox === 'block' && bot.blockAt(q.offset(0, 1, 0))?.boundingBox === 'block')
              return true
          }
          return false
        })
        return walled
      }
      if (!globalThis.allowAnimalKills) {
        note(
          'animal killing is disabled (set globalThis.allowAnimalKills = true only when the user names the animals)'
        )
        break
      }
      const cow = Object.values(bot.entities)
        .filter(
          (e) =>
            ['cow', 'mooshroom'].includes(e.name) &&
            !fails.has(e.id) &&
            e.position.distanceTo(bot.entity.position) < max &&
            !kept(e)
        )
        .sort((a, b) => a.position.distanceTo(bot.entity.position) - b.position.distanceTo(bot.entity.position))[0]
      if (!cow) {
        note('no cows in range')
        break
      }
      const weapon =
        bot.inventory.items().find((i) => i.name === 'diamond_axe') ||
        bot.inventory.items().find((i) => /_sword$/.test(i.name))
      if (weapon) await bot.equip(weapon, 'hand')
      const t0 = Date.now()
      while (bot.entities[cow.id] && Date.now() - t0 < 25000) {
        if (cow.position.distanceTo(bot.entity.position) > 3) {
          await go(cow.position, 2, 8000)
          continue
        }
        await bot.lookAt(cow.position.offset(0, cow.height * 0.6, 0), true)
        bot.attack(cow)
        await sleep(950) // axe cooldown
      }
      if (bot.entities[cow.id]) {
        fails.add(cow.id)
        continue
      }
      await pickup(6)
      note(`leather ${count('leather')}/${want}, beef ${count('beef')}`)
    }
    return count('leather')
  }

  // Craft + place a chest near pos and deposit `n` of item. Verifies against the chest's contents.
  async function chestDeposit(pos, itemName, n) {
    await go(pos, 2, 60000)
    if (!count('chest')) await L.craftGrid('chest', 1)
    const chestBlock = await L.placeClear('chest')
    note(`chest placed at ${chestBlock.position}`)
    const id = mcData.itemsByName[itemName].id
    const win = await bot.openContainer(chestBlock)
    await sleep(500)
    try {
      try {
        await win.deposit(id, null, n)
      } catch (e) {
        note('deposit() failed: ' + e.message)
      }
      await sleep(600)
      let inChest = win
        .containerItems()
        .filter((i) => i.name === itemName)
        .reduce((a, i) => a + i.count, 0)
      if (inChest < n) {
        // manual fallback: hold the stack, right-click one at a time into an empty chest slot
        const invSlot = win.slots.findIndex((s, i) => i >= win.inventoryStart && s?.name === itemName)
        const empty = win.slots.findIndex((s, i) => i < win.inventoryStart && !s)
        await bot.withHand(async () => {
          await bot.clickWindow(invSlot, 0, 0)
          for (let k = inChest; k < n; k++) await bot.clickWindow(empty, 1, 0)
          await bot.clickWindow(invSlot, 0, 0)
        })
        await sleep(600)
        inChest = win
          .containerItems()
          .filter((i) => i.name === itemName)
          .reduce((a, i) => a + i.count, 0)
      }
      return { chest: chestBlock.position.toString(), inChest, left: count(itemName) }
    } finally {
      win.close()
      await sleep(400)
    }
  }

  globalThis.S = { harvestCane, getLeather, chestDeposit, pickup, go }
  return Object.keys(globalThis.S)
}
