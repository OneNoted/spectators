// Eval body: establish a farm near the base, or at an explicitly selected farmSite.
if (F.load()) return { error: 'A farm is already recorded' }
const f = globalThis.farmSite || F.findSite(9)
if (!f) return { error: 'No suitable loaded site near the base' }
const note = (m) => log('[farm] ' + m)
const { x0, z0, G, size } = f
const ctr = F.center(f)
const melonCell = (c) => c.z === z0 + 1
const melonStem = (c) => melonCell(c) && (c.x - x0) % 2 === 1
const out = {}
// spare water while we're near the pool
if (F.count('bucket') && !F.count('water_bucket')) await F.fillBucket()
await F.go(ctr.offset(0, 1, 0), 3, 90000)
note(`site x ${x0}..${x0 + size - 1} z ${z0}..${z0 + size - 1} y ${G}`)

// 1) TEST one till first (hoe on grass -> farmland)
const hoe = F.item('diamond_hoe') || F.item('stone_hoe')
if (!hoe || !(F.item('bucket') || F.item('water_bucket')))
  return { error: 'Bring a stone or diamond hoe and a bucket' }
const first = F.cells(f).find((c) => !c.equals(ctr))
await F.near(first)
await bot.equip(hoe, 'hand')
await F.useOn(bot.blockAt(first))
await sleep(300)
out.testTill = bot.blockAt(first)?.name
if (out.testTill !== 'farmland')
  return { ...out, error: 'tilling did not work — stopping before touching more ground' }

// 2) water in the centre: dig the grass, pour with plain use-item aimed at the hole (buckets ignore use-on-block)
if (bot.blockAt(ctr)?.name !== 'water') {
  await F.near(ctr)
  if (bot.blockAt(ctr)?.name !== 'air') {
    try {
      await bot.dig(bot.blockAt(ctr), true)
    } catch {}
  }
  if (!F.item('water_bucket')) await F.fillBucket()
  await F.go(ctr.offset(2, 1, 0), 1, 20000)
  await bot.equip(F.item('water_bucket'), 'hand')
  await bot.lookAt(ctr.offset(0.5, 0.05, 0.5), true)
  bot.activateItem()
  await sleep(400)
  bot.deactivateItem()
  await sleep(400)
}
out.water = bot.blockAt(ctr)?.name
if (out.water !== 'water') return { ...out, error: 'water placement failed' }

// 3) till every other inner cell
for (const c of F.cells(f)) {
  if (c.equals(ctr)) continue
  const b = bot.blockAt(c)
  if (b?.name === 'farmland') continue
  const above = bot.blockAt(c.offset(0, 1, 0))
  if (above && above.name !== 'air') {
    try {
      await bot.dig(above, true)
    } catch {}
  }
  await F.near(c)
  await bot.equip(hoe, 'hand')
  await F.useOn(bot.blockAt(c))
}
out.farmland = F.cells(f).filter((c) => bot.blockAt(c)?.name === 'farmland').length

// 4) border: prefer jungle logs when available, otherwise use another carried log
let placed = 0
for (const b of F.border(f)) {
  const wood = F.item('jungle_log') || bot.inventory.items().find((item) => item.name.endsWith('_log'))
  if (wood && (await F.placeOn(b, wood.name))) placed++
}
out.border = `${placed}/${F.border(f).length}`

// 5) seeds: enough wheat seeds for the wheat cells
const wheatCells = F.cells(f).filter((c) => !c.equals(ctr) && !melonCell(c))
if (F.count('wheat_seeds') < wheatCells.length) await F.collectSeeds(wheatCells.length, 180000)
await F.go(ctr.offset(0, 1, 0), 3, 60000)

// 6) plant: melon stems on alternate cells of the first row, wheat elsewhere
let planted = 0
for (const c of F.cells(f)) {
  if (c.equals(ctr) || (melonCell(c) && !melonStem(c))) continue
  const seed = melonStem(c) ? 'melon_seeds' : 'wheat_seeds'
  if (!F.item(seed)) continue
  const fl = bot.blockAt(c)
  if (fl?.name !== 'farmland' || bot.blockAt(c.offset(0, 1, 0))?.name !== 'air') continue
  await F.near(c)
  await bot.equip(F.item(seed), 'hand')
  await F.useOn(fl)
  planted++
}
out.planted = planted

// 7) chest just outside the border (south side, middle)
const chestCell = new Vec3(ctr.x, G + 1, z0 + size)
if (!F.count('chest')) {
  try {
    await L.craftGrid('chest', 1)
  } catch (e) {
    out.chestErr = e.message
  }
}
if (F.count('chest')) {
  await F.placeOn(chestCell, 'chest')
  out.chest = bot.blockAt(chestCell)?.name === 'chest'
}

// 8) save + start the farmer loop
F.save({ ...f, chest: out.chest ? { x: chestCell.x, y: chestCell.y, z: chestCell.z } : null })
F.start()
note('done: farm built and farmer loop running')
return {
  ...out,
  seedsLeft: F.count('wheat_seeds'),
  melonSeedsLeft: F.count('melon_seeds'),
  me: bot.entity.position.floored().toString()
}
