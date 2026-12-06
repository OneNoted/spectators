// Eval body: watched job — go to the farm chest, deposit valuables + surplus, restock food/coal, bake bread, harvest, eat.
const f = F.load()
if (!f?.chest) return { error: 'no farm chest recorded' }
const chestPos = new Vec3(f.chest.x, f.chest.y, f.chest.z)
const KEEP = {
  torch: 64,
  coal: 32,
  cobblestone: 64,
  dirt: 16,
  jungle_log: 16,
  oak_log: 8,
  stick: 16,
  wheat_seeds: 32,
  melon_seeds: 8,
  bread: 16,
  melon_slice: 32,
  jungle_planks: 16
}
const TOOLS =
  /_(pickaxe|axe|shovel|hoe|sword|helmet|chestplate|leggings|boots)$|^(bucket|water_bucket|flint_and_steel|crafting_table|shears|fishing_rod)$/
const FOOD = /^(bread|melon_slice|cooked_|baked_potato|carrot|apple|beef|porkchop|mutton|chicken)$/
const inv = H.countStored
const near = (p) => p.offset(0.5, 0.5, 0.5).distanceTo(bot.entity.position.offset(0, 1.6, 0)) <= 4.2
async function openChest(ctx, pos) {
  const fb = F.load()
  const approach = new Vec3(pos.x, pos.y, fb ? fb.z0 + fb.size + 3 : pos.z + 3) // just south of the chest, outside the farm
  for (let a = 0; a < 3 && !near(pos); a++) {
    if (bot.entity.position.y < pos.y - 3) {
      globalThis.abortTunnel = false
      try {
        await T.ascendTo(approach, { reach: 2, shouldStop: () => ctx.aborted })
      } catch {}
    }
    await F.go(pos, 2, 25000)
  }
  if (!near(pos)) throw new Error('could not reach the farm chest')
  // a crafting table window left open by craftGrid can be mistaken for the chest: close stray windows, verify the type
  for (let a = 0; a < 3; a++) {
    if (bot.currentWindow) {
      try {
        bot.closeWindow(bot.currentWindow)
      } catch {}
      await sleep(400)
    }
    const w = await bot.openContainer(bot.blockAt(pos)).catch(() => null)
    if (w && /chest|generic_9x/.test(String(w.type))) return w
    try {
      if (w) w.close()
    } catch {}
    await sleep(600)
  }
  throw new Error('chest window did not open')
}
return J.run(
  'supply',
  async (ctx) => {
    ctx.step('heading to the farm chest', { travelling: true })
    let w = await openChest(ctx, chestPos)
    const deposited = {}
    let full = false
    // remember what's in storage (for planning builds without walking back to look)
    const snap = () => {
      try {
        const c = {}
        for (const i of w.containerItems()) c[i.name] = (c[i.name] || 0) + i.count
        process.mainModule
          .require('fs')
          .writeFileSync(
            process.cwd() + '/storage.json',
            JSON.stringify(
              { at: Date.now(), chest: f.chest, free: w.inventoryStart - w.containerItems().length, items: c },
              null,
              1
            )
          )
        return c
      } catch (e) {
        log('[job] supply: storage snapshot failed ' + e.message)
      }
    }
    try {
      snap()
      ctx.step('depositing')
      for (const it of [...bot.inventory.items()]) {
        if (TOOLS.test(it.name) || (FOOD.test(it.name) && it.name !== 'beef')) continue
        const keep = KEEP[it.name] ?? 0
        const extra = inv(it.name) - keep - (deposited[it.name] ? 0 : 0)
        if (extra <= 0) continue
        try {
          await w.deposit(it.type, null, Math.min(extra, it.count))
          deposited[it.name] = (deposited[it.name] || 0) + Math.min(extra, it.count)
        } catch (e) {
          if (/full|space/i.test(e.message)) {
            full = true
            break
          }
        }
      }
      ctx.step('restocking')
      const take = async (name, want) => {
        const have = inv(name)
        if (have >= want) return 0
        const inChest = w
          .containerItems()
          .filter((i) => i.name === name)
          .reduce((a, i) => a + i.count, 0)
        const n = Math.min(want - have, inChest)
        if (n > 0) {
          try {
            await w.withdraw(mcData.itemsByName[name].id, null, n)
          } catch (e) {
            log(`[job] supply: withdraw ${name} x${n} failed: ${e.message}`)
          }
          for (let i = 0; i < 10 && inv(name) < have + n; i++) await sleep(100)
        }
        return inv(name) - have // report what actually arrived, not what was asked for
      }
      ctx.result.took = {
        bread: await take('bread', 16),
        melon: await take('melon_slice', 24),
        wheat: await take('wheat', 30),
        coal: await take('coal', 32),
        torch: await take('torch', 64)
      }
      // spare pickaxe: tunnelling wears them out (one broke already) — keep two, crafted from stored diamonds
      const picks = inv('diamond_pickaxe')
      if (picks < 2) ctx.result.took.diamond = await take('diamond', 3 * (2 - picks))
      snap()
    } finally {
      w.close()
      await sleep(300)
    }
    ctx.result.deposited = deposited
    if (Object.keys(deposited).length)
      ctx.ok(
        `deposited ${Object.entries(deposited)
          .map(([k, v]) => k + ' x' + v)
          .join(', ')
          .slice(0, 120)}`
      )
    if (full) {
      ctx.step('chest full: building a second chest beside it')
      if (!F.item('chest')) {
        try {
          if (inv('jungle_planks') < 8)
            for (let k = 0; k < 2; k++) {
              const r = bot.recipesFor(mcData.itemsByName.jungle_planks.id, null, 1, null)[0]
              if (r) {
                await bot.craft(r, 1, null)
                await sleep(250)
              }
            }
          await L.craftGrid('chest', 1)
        } catch (e) {
          ctx.fail('chest craft: ' + e.message.slice(0, 30))
        }
      }
      const spot = [chestPos.offset(1, 0, 0), chestPos.offset(-1, 0, 0)].find(
        (p) => bot.blockAt(p)?.name === 'air' && bot.blockAt(p.offset(0, -1, 0))?.boundingBox === 'block'
      )
      if (spot && F.item('chest')) {
        await F.placeOn(spot, 'chest')
        ctx.ok('second chest placed (double chest)')
      }
      w = await openChest(ctx, chestPos)
      try {
        for (const it of [...bot.inventory.items()]) {
          if (TOOLS.test(it.name) || FOOD.test(it.name)) continue
          const extra = inv(it.name) - (KEEP[it.name] ?? 0)
          if (extra > 0) {
            try {
              await w.deposit(it.type, null, Math.min(extra, it.count))
            } catch {}
          }
        }
      } finally {
        w.close()
        await sleep(300)
      }
    }
    for (let k = inv('diamond_pickaxe'); k < 2 && inv('diamond') >= 3; k++) {
      ctx.step('crafting a spare diamond pickaxe')
      try {
        if (inv('stick') < 2) {
          if (inv('jungle_planks') + inv('oak_planks') < 2) {
            const r = bot.recipesFor(mcData.itemsByName.jungle_planks.id, null, 1, null)[0]
            if (r) await bot.craft(r, 1, null)
          }
          const r2 = bot.recipesFor(mcData.itemsByName.stick.id, null, 1, null)[0]
          if (r2) await bot.craft(r2, 1, null)
        }
        await L.craftGrid('diamond_pickaxe', 1)
        ctx.ok('crafted a spare diamond pickaxe')
      } catch (e) {
        ctx.fail('pickaxe craft: ' + e.message.slice(0, 40))
        break
      }
    }
    ctx.step('baking bread + harvesting')
    for (let k = 0; k < 6 && inv('wheat') >= 3 && inv('bread') < 16; k++) {
      try {
        await L.craftGrid('bread', 1)
      } catch {
        break
      }
    }
    const tbl = bot.findBlock({ matching: mcData.blocksByName.crafting_table.id, maxDistance: 5 })
    if (tbl && F.load()) {
      try {
        await bot.equip(F.item('diamond_axe') || F.item('diamond_pickaxe'), 'hand')
        await bot.dig(tbl, true)
        await F.pickup(null, 4)
      } catch {}
    }
    try {
      globalThis.farmPaused = false
      await F.tick()
    } catch {}
    ctx.step('eating')
    while (bot.food < 20) {
      const fd = bot.inventory.items().find((i) => /^(bread|melon_slice|cooked_)/.test(i.name))
      if (!fd) break
      await bot.equip(fd, 'hand')
      try {
        await bot.consume()
      } catch {
        break
      }
    }
    ctx.result.food = { bar: bot.food, bread: inv('bread'), melon: inv('melon_slice') }
    ctx.result.freeSlots = bot.inventory.emptySlotCount()
    ctx.ok('supplied')
  },
  { stallMs: 60000, moveMs: 25000 }
)
