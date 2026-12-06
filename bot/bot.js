// Persistent mineflayer bot (Minecraft 26.3) with a control panel, live viewer and chat commands.
//   Control panel:  http://127.0.0.1:3007      (command box, live view, log, screenshots)
//   Live viewer:    http://127.0.0.1:3008
//   CLI:            ./ctl cmd 'diamonds 5' | ./ctl status | ./ctl stop | ./ctl shot | ./ctl eval '<js>'
//   In-game chat:   "!<command>" from players listed in owners.json
// Commands: see HELP below.
const { countItems, gotoWithTimeout } = require('./scripts/primitives')

const fs = require('fs')
const path = require('path')
const http = require('http')
const { execFile } = require('child_process')
const mineflayer = require('mineflayer')
const { pathfinder, Movements, goals } = require('mineflayer-pathfinder')
const { Vec3 } = require('vec3')

const config = require('./config').loadConfig()
const DIR = __dirname
const LOG = path.join(DIR, 'bot.log')
const SHOTS = path.join(DIR, 'shots')
fs.mkdirSync(SHOTS, { recursive: true })
const ownersFile = path.join(DIR, 'owners.json')
const owners = () => {
  try {
    return JSON.parse(fs.readFileSync(ownersFile, 'utf8'))
  } catch {
    return []
  }
}

const logLines = []
function log(...a) {
  const line = `[${new Date().toLocaleTimeString('en-GB')}] ${a.map((x) => (typeof x === 'string' ? x : JSON.stringify(x))).join(' ')}`
  fs.appendFileSync(LOG, line + '\n')
  console.log(line)
  logLines.push(line)
  if (logLines.length > 300) logLines.shift()
}

const HELP = [
  'status                 position, health, food, inventory, current task',
  'stop                   stop the current task and stand still',
  'come <player>          walk to a visible player',
  'goto <x> <y> <z>       walk/dig to a position',
  'mine <block> [n]       mine the n nearest blocks of that type (e.g. mine coal_ore 5)',
  'pickaxe                work up to an iron pickaxe (wood -> stone -> iron, smelting included)',
  'diamonds [n]           get an iron pickaxe if needed, go to y=-54 and mine n diamonds (default 5)',
  'surface                dig/walk up to the surface',
  'eat                    eat now',
  'say <text>             send a chat message',
  'js <code>              run JavaScript in the bot (control panel only)',
  'help                   this list'
]

let bot, mcData, firstJoin
let task = null // { name, started }
let stopRequested = false
let viewer = null

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const fmtPos = (p) => (p ? `${p.x.toFixed(1)},${p.y.toFixed(1)},${p.z.toFixed(1)}` : '?')
class Stopped extends Error {}
const checkStop = () => {
  if (stopRequested) throw new Stopped('stopped')
}

function start() {
  bot = mineflayer.createBot({
    ...config.server,
    version: '26.3',
    username: config.username,
    auth: config.auth,
    profilesFolder: path.join(DIR, 'auth-cache'),
    onMsaCode: (d) => console.info(`MSA_CODE ${d.verification_uri} ${d.user_code}`)
  })
  bot.settingsConfig = config
  bot.loadPlugin(pathfinder)

  // Raw clientbound packet recorder for the spectator proxy (spectator.js, hot-loaded via eval).
  // globalThis.rawLog = [{ state, name, buf }] since the last login; transient spam is skipped.
  const SKIP = new Set([
    'keep_alive',
    'ping',
    'rel_entity_move',
    'entity_move_look',
    'entity_look',
    'entity_head_rotation',
    'entity_velocity',
    'sync_entity_position',
    'sound_effect',
    'entity_sound_effect',
    'world_particles',
    'animation',
    'swing_animation',
    'block_break_animation',
    'damage_event',
    'hurt_animation',
    'bundle_delimiter',
    'chunk_batch_start',
    'chunk_batch_finished',
    'acknowledge_player_digging',
    'player_chat',
    'system_chat',
    'profileless_chat',
    'action_bar'
  ])
  globalThis.rawLog = []
  globalThis.rawEvents = new (require('events'))() // emits ('packet', { state, name, buf }) for every clientbound packet
  bot._client.on('raw', (buf, meta) => {
    const rec = { state: meta.state, name: meta.name, buf: Buffer.from(buf) }
    if (
      meta.state === 'login' ||
      (meta.state === 'configuration' &&
        meta.name === 'select_known_packs' &&
        globalThis.rawLog.some((r) => r.state === 'play'))
    )
      globalThis.rawLog = []
    if ((meta.state === 'configuration' || meta.state === 'play') && !SKIP.has(meta.name))
      globalThis.rawLog.push(rec)
    globalThis.rawEvents.emit('packet', rec)
  })

  // 26.3 workaround: after equip, always (re)send the selected hotbar slot. Otherwise the
  // server can keep an old selection and e.g. eating silently does nothing.
  bot.once('spawn', () => {
    // nmp only signs commands whose own node has a message argument; /tell is a redirect to
    // /msg, so it goes out unsigned and the server rejects it. Use /msg directly.
    bot.whisper = (username, message) => bot.chat(`/msg ${username} ${message}`)
    const origEquip = bot.equip.bind(bot)
    bot.equip = async (item, dest) => {
      await origEquip(item, dest)
      if (!dest || dest === 'hand') bot._client.write('held_item_slot', { slotId: bot.quickBarSlot })
    }
    firstJoin ??= bot.entity.position.floored()
    bot.basePosition = config.world.base ? new Vec3(...config.world.base) : (bot.spawnPoint ?? firstJoin).clone()
    mcData = require('minecraft-data')(bot.version)
    const m = new Movements(bot)
    // Safe defaults: the pathfinder only walks. Digging goes through scripts/tunnel.js, which only
    // digs natural terrain and refuses the protected area around spawn/the house.
    m.canDig = false
    m.allow1by1towers = false
    m.allowParkour = true
    m.allowSprinting = true
    m.scafoldingBlocks = []
    bot.pathfinder.setMovements(m)
    bot.pathfinder.thinkTimeout = 20000
    log('SPAWNED', bot.username, fmtPos(bot.entity.position))
    // Load helper modules + survival guards (air guard, water-avoiding paths) on every connect.
    for (const f of [
      'guards.js',
      'tunnel.js',
      'lib.js',
      'surface.js',
      'farm.js',
      'minimap.js',
      'triggers.js',
      'spawns.js',
      'jobs.js',
      'notify.js',
      'autopilot.js'
    ]) {
      const p = path.join(DIR, 'scripts', f)
      try {
        delete require.cache[p]
        require(p)(bot, mcData, log)
      } catch (e) {
        log(`module ${f} failed: ${e.message}`)
      }
    }
    try {
      const p = path.join(DIR, 'spectator.js')
      if (fs.existsSync(p)) {
        globalThis.spec?.close?.()
        delete require.cache[p]
        globalThis.spec = require(p)(bot, { log })
      }
    } catch (e) {
      log('spectator failed: ' + e.message)
    }
    if (!viewer) {
      try {
        viewer = require('./viewer')(bot, { port: 3008, viewDistance: 4, log })
      } catch (e) {
        log('viewer failed', e.message)
      }
    }
  })
  bot.on('health', () => {
    autoEat().catch(() => {})
  })
  bot.on('messagestr', (m, pos) => {
    if (pos !== 'game_info') log('CHAT', m)
  })
  bot.on('chat', (username, message) => onChat(username, message))
  bot.on('whisper', (username, message) => onChat(username, message, true))
  let duplicateLogin = false
  bot.on('kicked', (r) => {
    log('KICKED', r)
    // Someone (the account owner) logged in with this account: never fight them for it.
    if (JSON.stringify(r).includes('duplicate_login')) duplicateLogin = true
  })
  bot.on('error', (e) => log('ERROR', e.message))
  bot.on('death', () => {
    log('DIED at', fmtPos(bot.entity.position))
    H.stop()
  })
  bot.on('end', (r) => {
    if (viewer) {
      viewer.close()
      viewer = null
    }
    clearInterval(defendTimer)
    if (duplicateLogin) {
      log('END: account logged in elsewhere — staying offline. Restart the mcbot service to reconnect.')
      return
    }
    log('END', r, '- reconnecting in 20s')
    setTimeout(start, 20000)
  })
  const defendTimer = setInterval(defend, 400)
}

// ---------- survival reflexes ----------
let eating = false
const BAD_FOOD = [
  'rotten_flesh',
  'spider_eye',
  'poisonous_potato',
  'pufferfish',
  'chorus_fruit',
  'suspicious_stew'
]
async function autoEat(force = false) {
  if (eating || bot?._client.ended || !mcData || bot.food === undefined) return
  if (!force && bot.food >= 18) return // keep food >= 18 so health regenerates
  const food = bot.inventory
    .items()
    .filter((i) => mcData.foodsByName[i.name] && !BAD_FOOD.includes(i.name))
    .sort((a, b) => mcData.foodsByName[b.name].foodPoints - mcData.foodsByName[a.name].foodPoints)[0]
  if (!food) return
  eating = true
  try {
    await bot.equip(food, 'hand')
    // consume() can hang forever (hand swapped mid-eat, window opened, relog): it used to leave eating=true and the bot starved
    const r = await Promise.race([
      bot.consume().then(() => 'ok'),
      new Promise((res) => setTimeout(() => res('timeout'), 6000))
    ])
    if (r === 'timeout') {
      log('eat timed out (consume hung) — will retry')
      try {
        bot.deactivateItem()
      } catch {}
    } else log('ate', food.name, '-> food', bot.food, 'health', bot.health?.toFixed(1))
  } catch (e) {
    log('eat failed', e.message)
  } finally {
    eating = false
  }
}
// belt and braces: don't rely only on 'health' events to trigger eating
setInterval(() => {
  if (bot?.entity && !bot._client?.ended) autoEat().catch(() => {})
}, 5000)

let lastHit = 0
function defend() {
  if (!bot?.entity || !mcData || eating || Date.now() - lastHit < 650) return
  if (bot.entity.isInWater || globalThis.underwaterDanger) return // never fight underwater
  const me = bot.entity.position
  const mob = Object.values(bot.entities)
    .filter((e) => e.type === 'hostile' && e.position.distanceTo(me) < 3.5)
    .sort((a, b) => a.position.distanceTo(me) - b.position.distanceTo(me))[0]
  if (!mob) return
  lastHit = Date.now()
  ;(async () => {
    const weapon =
      bot.inventory.items().find((i) => /_sword$/.test(i.name)) ||
      bot.inventory.items().find((i) => /_axe$/.test(i.name))
    if (weapon && bot.heldItem?.name !== weapon.name && !bot.targetDigBlock) await bot.equip(weapon, 'hand')
    await bot.lookAt(mob.position.offset(0, mob.height * 0.8, 0), true)
    bot.attack(mob)
    log('defend: hit', mob.name)
  })().catch((e) => log('defend error', e.message))
}

// ---------- helpers ----------
const H = {
  world: config.world,
  landmark(name) {
    if (config.world[name]) return new Vec3(...config.world[name])
    const farm = globalThis.F?.load()
    if (!farm) return bot.basePosition.clone()
    const center = globalThis.F.center(farm)
    return name === 'home' ? center.offset(0, 1, (farm.size >> 1) + 3) : center
  },
  status() {
    if (!bot?.entity || bot._client.ended) return { connected: false, task: task?.name }
    return {
      connected: true,
      user: bot.username,
      pos: fmtPos(bot.entity.position),
      dim: bot.game.dimension,
      health: +(bot.health ?? 0).toFixed(1),
      food: bot.food,
      time: bot.time?.timeOfDay,
      task: task?.name || null,
      held: bot.heldItem?.name,
      inventory: H.inv(),
      nearbyHostiles: Object.values(bot.entities)
        .filter((e) => e.type === 'hostile' && e.position.distanceTo(bot.entity.position) < 16)
        .map((e) => `${e.name}@${e.position.distanceTo(bot.entity.position).toFixed(0)}`),
      players: Object.keys(bot.players)
    }
  },
  inv() {
    const c = {}
    for (const i of bot.inventory.items()) c[i.name] = (c[i.name] || 0) + i.count
    return c
  },
  count(match) {
    return countItems(bot.inventory.items(), match)
  },
  countStored(name) {
    return countItems(bot.inventory.slots.slice(9), name)
  },
  has(re) {
    return H.count(re) > 0
  },
  blockIds(names) {
    return []
      .concat(names)
      .map((n) => mcData.blocksByName[n]?.id)
      .filter((x) => x !== undefined)
  },
  find(names, { max = 64, count = 20 } = {}) {
    return bot
      .findBlocks({ matching: H.blockIds(names), maxDistance: max, count })
      .map((p) => ({
        name: bot.blockAt(p)?.name,
        pos: `${p.x},${p.y},${p.z}`,
        dist: +p.distanceTo(bot.entity.position).toFixed(1)
      }))
  },
  async goto(goal) {
    checkStop()
    await gotoWithTimeout(bot, goal)
    checkStop()
  },
  async digAt(pos) {
    const b = bot.blockAt(pos)
    if (!b || ['air', 'cave_air', 'void_air', 'water', 'lava'].includes(b.name)) return false
    const tool = bestTool(b)
    if (tool) await bot.equip(tool, 'hand')
    if (!b.canHarvest(bot.heldItem?.type ?? null))
      throw new Error(`cannot harvest ${b.name} with ${bot.heldItem?.name || 'hand'}`)
    await bot.dig(b, true)
    return true
  },
  async pickupNearby(radius = 6) {
    for (let k = 0; k < 4; k++) {
      const drop = Object.values(bot.entities).find(
        (e) =>
          e.name === 'item' &&
          e.position.distanceTo(bot.entity.position) < radius &&
          e.position.distanceTo(bot.entity.position) > 0.8
      )
      if (!drop) break
      try {
        await H.goto(new goals.GoalNear(drop.position.x, drop.position.y, drop.position.z, 0.5))
      } catch (e) {
        if (e instanceof Stopped) throw e
        break
      }
    }
    await sleep(250)
  },
  // Mine up to n of the nearest blocks with these names.
  async mine(names, n = 1, { max = 64 } = {}) {
    names = [].concat(names)
    let got = 0
    const skip = new Set()
    while (got < n) {
      checkStop()
      const target = bot
        .findBlocks({ matching: H.blockIds(names), maxDistance: max, count: 64 })
        .find((p) => !skip.has(p.toString()) && bot.blockAt(p)?.canHarvest(bestToolTypeFor(bot.blockAt(p))))
      if (!target) {
        log(`mine: no more harvestable ${names.join('/')} within ${max}`)
        break
      }
      const bname = bot.blockAt(target).name
      log(`mine: ${bname} at ${target} (${target.distanceTo(bot.entity.position).toFixed(1)} away)`)
      try {
        await H.goto(new goals.GoalNear(target.x, target.y, target.z, 2))
        if (await H.digAt(target)) got++
        await H.pickupNearby()
        log(`mine: ${got}/${n} done`)
      } catch (e) {
        if (e instanceof Stopped) throw e
        log('mine: skipping', target.toString(), '-', e.message)
        skip.add(target.toString())
        if (skip.size > 12) break
      }
    }
    return got
  },
  async placeNear(itemName) {
    const item = bot.inventory.items().find((i) => i.name === itemName)
    if (!item) throw new Error('no ' + itemName)
    const base = bot.entity.position.floored()
    for (const [dx, dy, dz] of [
      [1, 0, 0],
      [-1, 0, 0],
      [0, 0, 1],
      [0, 0, -1],
      [1, 0, 1],
      [-1, 0, -1],
      [1, 0, -1],
      [-1, 0, 1],
      [1, 1, 0],
      [-1, 1, 0],
      [0, 1, 1],
      [0, 1, -1]
    ]) {
      const spot = bot.blockAt(base.offset(dx, dy, dz))
      const ground = bot.blockAt(base.offset(dx, dy - 1, dz))
      if (ground && ground.boundingBox === 'block' && spot && ['air', 'cave_air'].includes(spot.name)) {
        await bot.equip(item, 'hand')
        await bot.placeBlock(ground, new Vec3(0, 1, 0))
        return bot.blockAt(spot.position)
      }
    }
    // dig out a spot next to us and retry once
    const side = base.offset(1, 0, 0)
    await H.digAt(side)
    const ground = bot.blockAt(side.offset(0, -1, 0))
    await bot.equip(item, 'hand')
    await bot.placeBlock(ground, new Vec3(0, 1, 0))
    return bot.blockAt(side)
  },
  async station(blockName) {
    const found = bot.findBlock({ matching: mcData.blocksByName[blockName].id, maxDistance: 32 })
    if (found) {
      if (found.position.distanceTo(bot.entity.position) > 4)
        await H.goto(new goals.GoalNear(found.position.x, found.position.y, found.position.z, 2))
      return bot.blockAt(found.position)
    }
    if (!H.has(blockName)) {
      if (blockName === 'crafting_table') await ensurePlanks(4) // table recipe is 2x2, needs no table
      await H.craft(blockName, 1)
    }
    const placed = await H.placeNear(blockName)
    log('placed', blockName)
    return placed
  },
  async craft(name, count = 1) {
    const item = mcData.itemsByName[name]
    let recipe = bot.recipesFor(item.id, null, 1, null)[0]
    let table = null
    if (!recipe && name === 'crafting_table') throw new Error('not enough planks for a crafting table')
    if (!recipe) {
      table = await H.station('crafting_table')
      recipe = bot.recipesFor(item.id, null, 1, table)[0]
    }
    if (!recipe) throw new Error('missing materials for ' + name)
    const times = Math.ceil(count / recipe.result.count)
    // 26.3 table recipes need explicit window clicks; the inventory grid still works normally.
    if (table && L.RECIPES[name]) await L.craftGrid(name, times, table)
    else await bot.craft(recipe, times, table)
    log('crafted', name, 'x', times * recipe.result.count)
  },
  async smelt(inputName, n) {
    const furnaceBlock = await H.station('furnace')
    const furnace = await bot.openFurnace(furnaceBlock)
    try {
      const fuel =
        ['coal', 'charcoal'].find((f) => H.has(f)) ||
        bot.inventory.items().find((i) => /_planks$|_log$/.test(i.name))?.name
      if (!fuel) throw new Error('no fuel')
      const per = ['coal', 'charcoal'].includes(fuel) ? 8 : 1.5
      await furnace.putFuel(mcData.itemsByName[fuel].id, null, Math.min(Math.ceil(n / per), H.count(fuel)))
      await furnace.putInput(mcData.itemsByName[inputName].id, null, n)
      log(`smelting ${n} ${inputName} with ${fuel}`)
      let taken = 0
      const deadline = Date.now() + n * 11000 + 20000
      while (taken < n && Date.now() < deadline) {
        checkStop()
        await sleep(2000)
        if (furnace.outputItem()) taken += (await furnace.takeOutput()).count
      }
      log('smelted', taken)
    } finally {
      furnace.close()
    }
  },
  async eat() {
    await autoEat(true)
  },
  stop() {
    stopRequested = true
    bot?.pathfinder?.stop()
    try {
      bot?.stopDigging()
    } catch {}
    return 'stopping'
  }
}

// Fastest inventory item that can actually harvest the block (null = bare hand is fine / best).
// pathfinder.bestHarvestTool ignores harvest requirements (picks a wooden pickaxe for iron).
const TIER = ['wooden', 'stone', 'golden', 'copper', 'iron', 'diamond', 'netherite']
function bestTool(block) {
  const kind = (i) => i.name.slice(i.name.lastIndexOf('_') + 1) // pickaxe / axe / shovel / hoe / sword
  const tools = bot.inventory
    .items()
    .filter((i) => /_(pickaxe|axe|shovel|hoe|sword)$/.test(i.name))
    .filter((i) => !block.harvestTools || block.harvestTools[i.type])
    .filter((i) => block.material === 'mineable/' + kind(i) || (block.harvestTools && block.harvestTools[i.type]))
    .sort((a, b) => TIER.indexOf(b.name.split('_')[0]) - TIER.indexOf(a.name.split('_')[0]))
  return tools[0] || null
}
function bestToolTypeFor(block) {
  const tool = bestTool(block)
  return tool ? tool.type : null
}

// ---------- progression ----------
const LOGS = /_log$/
const PLANKS = /_planks$/
async function ensureSticks(n) {
  if (H.count('stick') < n) {
    await ensurePlanks(2)
    await H.craft('stick', n)
  }
}
async function ensurePlanks(n) {
  while (H.count(PLANKS) < n) {
    checkStop()
    const log_ = bot.inventory.items().find((i) => LOGS.test(i.name))
    if (!log_) await getLogs(Math.ceil((n - H.count(PLANKS)) / 4) + 1)
    const l = bot.inventory.items().find((i) => LOGS.test(i.name))
    await H.craft(l.name.replace(/_log$/, '_planks'), 4)
  }
}
async function getLogs(n) {
  const logNames = Object.keys(mcData.blocksByName).filter((x) => /_log$/.test(x) && !/stripped/.test(x))
  if (!bot.findBlock({ matching: H.blockIds(logNames), maxDistance: 64 })) {
    log('no trees in view, heading to the surface')
    await surface()
  }
  const got = await H.mine(logNames, n, { max: 96 })
  if (got === 0) throw new Error('could not find any trees')
}
async function surface() {
  const p = bot.entity.position
  let top = null
  for (let y = 319; y > p.y; y--) {
    const b = bot.blockAt(new Vec3(p.x, y, p.z))
    if (b && b.boundingBox === 'block') {
      top = y
      break
    }
  }
  if (top === null) return
  log('surface: heading up to y', top + 1)
  await H.goto(new goals.GoalY(top + 1))
}
const COBBLE = /^(cobblestone|cobbled_deepslate|blackstone)$/
// Mine until have() reaches want (drops are sometimes missed, so re-check the inventory).
async function mineUntil(names, have, want, max = 64) {
  for (let tries = 0; have() < want && tries < 5; tries++) {
    const got = await H.mine(names, want - have(), { max })
    if (got === 0) break
    await sleep(500)
  }
}
function bestPickTier() {
  const order = ['netherite', 'diamond', 'iron', 'stone', 'wooden']
  for (const t of order) if (H.has(`${t}_pickaxe`) || (t === 'stone' && H.has('stone_pickaxe'))) return t
  return null
}
async function getIronPickaxe() {
  if (['iron', 'diamond', 'netherite'].includes(bestPickTier())) {
    log('already have an iron+ pickaxe')
    return
  }
  if (!bestPickTier()) {
    log('step: wooden pickaxe')
    await ensurePlanks(7)
    await ensureSticks(2)
    await H.craft('wooden_pickaxe', 1)
  }
  if (bestPickTier() === 'wooden') {
    log('step: stone pickaxe')
    await mineUntil(['stone', 'deepslate', 'cobblestone'], () => H.count(COBBLE), 3)
    await ensureSticks(2)
    await H.craft('stone_pickaxe', 1)
  }
  log('step: iron')
  await mineUntil(['iron_ore', 'deepslate_iron_ore'], () => H.count('raw_iron') + H.count('iron_ingot'), 3, 96)
  if (H.count('raw_iron') + H.count('iron_ingot') < 3) throw new Error('could not find enough iron nearby')
  if (!H.has('coal') && !H.has('charcoal')) {
    try {
      await H.mine(['coal_ore', 'deepslate_coal_ore'], 1, { max: 32 })
    } catch (e) {
      if (e instanceof Stopped) throw e
    }
  }
  if (!H.has('coal') && H.count(PLANKS) + H.count(LOGS) * 4 < 3) await ensurePlanks(3)
  if (!H.has('furnace') && !bot.findBlock({ matching: mcData.blocksByName.furnace.id, maxDistance: 4 })) {
    await mineUntil(['stone', 'deepslate'], () => H.count(COBBLE), 8)
  }
  if (H.count('iron_ingot') < 3)
    await H.smelt('raw_iron', Math.min(H.count('raw_iron'), 3 - H.count('iron_ingot')))
  await ensureSticks(2)
  await H.craft('iron_pickaxe', 1)
  log('got an iron pickaxe!')
}
async function getDiamonds(n = 5) {
  await getIronPickaxe()
  const target = () => H.count('diamond')
  const startCount = target()
  const ores = ['diamond_ore', 'deepslate_diamond_ore']
  if (bot.entity.position.y > -50) {
    log('descending to y=-54')
    await H.goto(new goals.GoalY(-54))
  }
  const dirs = [
    [1, 0],
    [0, 1],
    [-1, 0],
    [0, -1]
  ]
  let leg = 0
  while (target() - startCount < n) {
    checkStop()
    const want = n - (target() - startCount)
    const got = await H.mine(ores, want, { max: 32 })
    if (got > 0) {
      log(`diamonds: ${target() - startCount}/${n}`)
      continue
    }
    const [dx, dz] = dirs[leg++ % 4]
    const p = bot.entity.position.floored()
    log(`diamonds: none in range, tunnelling 24 blocks ${['east', 'south', 'west', 'north'][(leg - 1) % 4]}`)
    await H.goto(new goals.GoalBlock(p.x + dx * 24, -54, p.z + dz * 24))
  }
  bot.chat(`Got ${n} diamonds!`)
  log('DONE: diamonds', target())
}

// ---------- commands ----------
function runTask(name, fn) {
  if (task) return `busy with "${task.name}" — send "stop" first`
  stopRequested = false
  const me = (task = { name, started: Date.now() })
  log('task start:', name)
  fn()
    .then((r) => log('task done:', name, r ?? ''))
    .catch((e) => log(e instanceof Stopped ? `task stopped: ${name}` : `task failed: ${name} - ${e.message}`))
    .finally(() => {
      if (task !== me) return // a newer task owns the pathfinder now
      task = null
      bot?.pathfinder?.setGoal(null)
    })
  return `started: ${name}`
}

async function command(text, { from = 'panel', allowJs = false } = {}) {
  const [cmd, ...args] = text.trim().split(/\s+/)
  log(`command from ${from}: ${text}`)
  switch ((cmd || '').toLowerCase()) {
    case 'help':
      return HELP.join('\n')
    case 'status':
      return H.status()
    case 'stop': {
      H.stop()
      for (let i = 0; i < 40 && task; i++) await sleep(100) // let the task unwind
      return task ? `stopping "${task.name}"…` : 'stopped'
    }
    case 'eat':
      await H.eat()
      return `food ${bot.food}`
    case 'say':
      bot.chat(args.join(' '))
      return 'said'
    case 'come': {
      const name = args[0] || (from !== 'panel' ? from : null)
      const p = name && bot.players[name]?.entity
      if (!p) return `can't see ${name || '(no player given)'}`
      return runTask(`come ${name}`, () => H.goto(new goals.GoalNear(p.position.x, p.position.y, p.position.z, 2)))
    }
    case 'goto': {
      const [x, y, z] = args.map(Number)
      if ([x, y, z].some(Number.isNaN)) return 'usage: goto x y z'
      return runTask(`goto ${x} ${y} ${z}`, () => H.goto(new goals.GoalBlock(x, y, z)))
    }
    case 'mine': {
      const name = args[0]
      const n = +(args[1] || 1)
      if (!name || !mcData.blocksByName[name]) return 'usage: mine <block_name> [n]'
      return runTask(`mine ${name} ${n}`, () => H.mine([name], n))
    }
    case 'pickaxe':
      return runTask('iron pickaxe', getIronPickaxe)
    case 'diamonds':
      return runTask(`diamonds ${+(args[0] || 5)}`, () => getDiamonds(+(args[0] || 5)))
    case 'surface':
      return runTask('surface', surface)
    case 'js': {
      if (!allowJs) return 'js is only allowed from the control panel'
      const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor
      const code = text.trim().slice(2)
      const params = ['bot', 'H', 'Vec3', 'mcData', 'goals', 'log', 'sleep']
      let fn
      try {
        fn = new AsyncFunction(...params, 'return (' + code + '\n)')
      } catch {
        fn = new AsyncFunction(...params, code)
      }
      return await fn(bot, H, Vec3, mcData, goals, log, sleep)
    }
    default:
      return `unknown command "${cmd}" — try help`
  }
}

function onChat(username, message, whisper = false) {
  if (!bot || username === bot.username || !message.startsWith('!')) return
  if (!owners().includes(username)) return
  command(message.slice(1), { from: username })
    .then((r) => {
      const out = typeof r === 'string' ? r : JSON.stringify(r)
      const reply = out.split('\n')[0].slice(0, 200)
      whisper ? bot.whisper(username, reply) : bot.chat(reply)
    })
    .catch((e) => bot.chat('error: ' + e.message.slice(0, 150)))
}

// ---------- screenshots ----------
function screenshot() {
  return new Promise((resolve, reject) => {
    const file = path.join(SHOTS, `shot-${new Date().toISOString().replace(/[:.]/g, '-')}.png`)
    execFile(
      'chromium',
      [
        '--headless=new',
        '--no-sandbox',
        '--hide-scrollbars',
        '--use-angle=swiftshader',
        '--enable-unsafe-swiftshader',
        '--ignore-gpu-blocklist',
        '--window-size=1280,720',
        '--virtual-time-budget=12000',
        `--screenshot=${file}`,
        'http://127.0.0.1:3008/'
      ],
      { timeout: 60000 },
      (err) => {
        if (fs.existsSync(file)) {
          fs.copyFileSync(file, path.join(SHOTS, 'latest.png'))
          resolve(file)
        } else reject(err || new Error('no screenshot written'))
      }
    )
  })
}

// ---------- HTTP: control panel + API ----------
const PANEL = fs.readFileSync(path.join(DIR, 'panel.html'), 'utf8')
http
  .createServer(async (req, res) => {
    const send = (code, obj, type = 'application/json') => {
      res.writeHead(code, { 'content-type': type, 'cache-control': 'no-store' })
      res.end(type === 'application/json' ? JSON.stringify(obj, null, 1) : obj)
    }
    const body = async () => {
      let b = ''
      for await (const c of req) b += c
      return b
    }
    try {
      const url = new URL(req.url, 'http://x')
      if (url.pathname === '/') return send(200, PANEL, 'text/html')
      if (url.pathname === '/status') return send(200, H.status())
      if (url.pathname === '/log')
        return send(200, logLines.slice(-(+url.searchParams.get('n') || 80)).join('\n'), 'text/plain')
      if (url.pathname === '/stop') {
        H.stop()
        return send(200, { ok: true })
      }
      if (url.pathname === '/shot') {
        const f = await screenshot()
        return send(200, { ok: true, file: f })
      }
      if (url.pathname === '/shot.png') {
        return send(200, fs.readFileSync(path.join(SHOTS, 'latest.png')), 'image/png')
      }
      if (url.pathname === '/cmd' && req.method === 'POST') {
        // Never act on a stale world: refuse commands while disconnected (e.g. after a duplicate-login kick).
        if (!bot || bot._client?.ended || !bot.entity)
          return send(503, {
            ok: false,
            error: 'bot is OFFLINE (kicked/disconnected) — reconnect first; world data is stale'
          })
        try {
          return send(200, { ok: true, result: await command(await body(), { allowJs: true }) })
        } catch (e) {
          return send(500, { ok: false, error: e.message })
        }
      }
      send(404, { error: 'not found' })
    } catch (e) {
      send(500, { error: e.message })
    }
  })
  .listen(3007, '127.0.0.1', () => log('control panel on http://127.0.0.1:3007'))

start()
