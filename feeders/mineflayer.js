// spectators feeder for mineflayer bots: the only part of the spectator cam that runs inside the bot.
//
// It streams the bot's clientbound packets (exact server bytes) plus a little live state (pose,
// health, inventory, chat) to spectators over TCP. It never writes anything to the bot's connection.
//
// Install once per bot process; it follows the bot across reconnects by itself (it wraps
// mineflayer.createBot and attaches to each new bot when it spawns):
//
//   const start = require('./feeders/mineflayer.js')
//   globalThis.spec = start(bot, { port: 25567, log: console.log })
//
// spectators can also install it for you through a control panel; see `[feed.inject]` in the config.
//
// To have the lobby say what the bot is up to, pass `activity`: a function that is called with the
// current bot about once a second and returns a short line ("mining diamonds"), or nothing.
//
// Wire format (both directions): [u32 BE length of the rest][u8 type][payload]; see README.md.
'use strict'
const net = require('net')
const path = require('path')

const T = {
  HELLO: 1,
  CONF: 2,
  PLAY: 3,
  POSE: 4,
  STATUS: 5,
  CHAT: 6,
  HISTORY_DONE: 7,
  SNAP: 8,
  SWING: 9,
  DIG: 10,
  EQUIP: 11,
  OFFLINE: 12,
  INV: 13,
  TIME: 14,
  CONTAINER: 15
}
const R = { SNAP_REQ: 0x81 }
// Blocks whose window shows what is stored in them (not a crafting table or an anvil, whose slots are only a workspace).
const STORES = /^(.*_)?(chest|shulker_box|furnace)$|^(barrel|smoker|hopper|dispenser|dropper|brewing_stand|lectern|crafter)$/
const MAX_BACKLOG = 96 * 1024 * 1024
const HISTORY_SLICE = 256 * 1024 // bytes of history written per step; the next step waits for the socket to drain

/** Attach to the raw packet recorder. Returns { attach, close, port } for reconnects and reloads. */
module.exports = function start(
  initialBot,
  { port = Number(process.env.BOT_SPECTATOR_PORT ?? 25567), log = console.log, test = false, activity = null } = {}
) {
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new RangeError('Tap port must be an integer from 1 to 65535')
  const key = test ? '__specTapTest' : '__specTap'
  try {
    globalThis[key]?.close()
  } catch {}
  const L = (...a) => {
    try {
      log(test ? 'SPECTAP(test)' : 'SPECTAP', ...a)
    } catch {}
  }
  const base = process.mainModule.path
  const nmpDir = path.dirname(require.resolve('minecraft-protocol/package.json', { paths: [base] }))
  const { createDeserializer } = require(path.join(nmpDir, 'src/transforms/serializer'))
  const mineflayer = require(require.resolve('mineflayer', { paths: [base] }))
  const conv = require(
    path.join(path.dirname(require.resolve('mineflayer/package.json', { paths: [base] })), 'lib/conversions')
  )
  let proto = null

  function readVarInt(buf, off) {
    let v = 0
    let s = 0
    let i = off
    for (;;) {
      const b = buf[i++]
      v |= (b & 0x7f) << s
      if (!(b & 0x80)) break
      s += 7
      if (s > 35) throw new Error('varint')
    }
    return { value: v, size: i - off }
  }
  // nmp's topBitSetTerminatedArray reader clears the "more entries" bit inside the packet buffer while
  // parsing, so every recorded set_equipment with >1 entry is corrupted. Walk the entries with nmp's Slot
  // reader and put the bits back. Returns null if the packet doesn't walk cleanly (then it's dropped).
  function repairEquipment(src) {
    const buf = Buffer.from(src)
    try {
      let off = readVarInt(buf, 0).size
      off += readVarInt(buf, off).size // entity id
      const slots = []
      while (off < buf.length) {
        slots.push(off)
        off += 1
        off += proto.read(buf, off, 'Slot').size
      }
      if (off !== buf.length || !slots.length) return null
      for (let i = 0; i < slots.length; i++)
        buf[slots[i]] = i < slots.length - 1 ? buf[slots[i]] | 0x80 : buf[slots[i]] & 0x7f
      return buf
    } catch {
      return null
    }
  }
  const fix = (name, buf) => (name === 'entity_equipment' ? repairEquipment(buf) : buf)

  // ---------- connection to the proxy ----------
  let sock = null
  let live = false
  let queue = []
  let corked = false
  function frame(type, payload) {
    const p =
      payload == null ? Buffer.alloc(0) : Buffer.isBuffer(payload) ? payload : Buffer.from(JSON.stringify(payload))
    const h = Buffer.allocUnsafe(5)
    h.writeUInt32BE(p.length + 1, 0)
    h[4] = type
    return [h, p]
  }
  function rawWrite(parts) {
    if (!sock || sock.destroyed) return
    if (!corked) {
      corked = true
      sock.cork()
      setImmediate(() => {
        corked = false
        try {
          sock?.uncork()
        } catch {}
      })
    }
    sock.write(parts[0])
    if (parts[1].length) sock.write(parts[1])
    if (sock.writableLength > MAX_BACKLOG) {
      L('proxy is not reading; dropping it')
      sock.destroy()
    }
  }
  // TIME says when the packets after it were received (unix ms), so a replayed history is dated by
  // when it happened, not by when the proxy heard about it. One per second of packets is enough.
  let stamped = 0 // the second the stream was last told about
  function timeFrame(ms) {
    const b = Buffer.allocUnsafe(8)
    b.writeBigUInt64BE(BigInt(ms))
    return frame(T.TIME, b)
  }
  function sendPacket(type, buf, ms) {
    if (!sock) return
    const sec = Math.floor(ms / 1000)
    if (sec !== stamped) {
      stamped = sec
      send(T.TIME, timeFrame(ms)[1])
    }
    send(type, buf)
  }
  // A recorder that doesn't date its packets (`rec.t`) gets the time from us, from the moment we attach.
  function dateRecords(ms) {
    const log = globalThis.rawLog
    for (let i = log.length - 1; i >= 0 && log[i].t === undefined; i--) log[i].t = ms
  }
  function send(type, payload) {
    if (!sock) return
    const f = frame(type, payload)
    if (live) rawWrite(f)
    else queue.push(f)
  }

  // ---------- attachment to one bot ----------
  let att = null // { bot, client, detach() }

  function alive(b) {
    return (
      b && b.entity && b._client && !b._client.ended && b._client.state === 'play' && !b._client.socket?.destroyed
    )
  }

  function attach(b) {
    if (att && att.bot === b) return
    if (att) att.detach('replaced')
    if (!alive(b) && !test) {
      // still logging in? attach when it spawns; otherwise the createBot hook catches the next bot
      if (b && b._client && !b._client.ended)
        b.once('spawn', () => {
          try {
            if (globalThis[key] === api) attach(b)
          } catch (e) {
            L('attach failed', e.message)
          }
        })
      L('bot is not in a world right now; waiting for it')
      return
    }
    if (!Array.isArray(globalThis.rawLog)) {
      L('rawLog missing')
      return
    }
    proto = createDeserializer({ state: 'play', isServer: false, version: b.version, noErrorLogging: true }).proto
    const client = b._client
    const a = { bot: b, client }
    att = a

    const onPacket = (data, meta, buffer, fullBuffer) => {
      if (!sock || att !== a) return
      if (meta.state !== 'play' && meta.state !== 'configuration') return
      const buf = fix(meta.name, fullBuffer || buffer)
      const now = Date.now()
      dateRecords(now)
      if (buf) sendPacket(meta.state === 'play' ? T.PLAY : T.CONF, buf, now)
      if (meta.state === 'play') {
        try {
          watchWindows(meta.name, data)
        } catch (e) {
          L('container error', e.message)
        }
      }
      trackInventory(meta.name, buf, true)
    }
    client.on('packet', onPacket)

    // ---------- the containers the bot opens ----------
    // The server's open_window doesn't say which block the window belongs to, but the bot's own request
    // just before it does. The server answers requests in order and acknowledges each by its sequence
    // number once it is done with it, so a window that opens belongs to the oldest request to use a
    // storage block that hasn't been acknowledged yet. This only listens: nothing is written for it.
    const asked = [] // { seq, at, block, also, t }
    let open = null // { id, menu, title, at, also, block, dim, size, slots, timer }
    let early = null // a window's contents that arrived before its open_window
    let parsed = null // { id, items }: the last window's stacks as the bot's own parser read them
    let ChatMessage = null
    try {
      ChatMessage = require(require.resolve('prismarine-chat', { paths: [base] }))(b.registry)
    } catch {}
    const plain = (title) => {
      try {
        return ChatMessage ? ChatMessage.fromNotch(title).toString() : null
      } catch {
        return null
      }
    }
    // The other half of a double chest: a left half's partner is clockwise of the way it faces.
    function otherHalf(blk) {
      const p = blk.getProperties ? blk.getProperties() : {}
      if (p.type !== 'left' && p.type !== 'right') return null
      const cw = { north: [1, 0], east: [0, 1], south: [-1, 0], west: [0, -1] }[p.facing]
      if (!cw) return null
      const s = p.type === 'left' ? 1 : -1
      return [blk.position.x + cw[0] * s, blk.position.y, blk.position.z + cw[1] * s]
    }
    function noteUse(p) {
      const l = p.location
      const at = typeof l.floored === 'function' ? l : new b.entity.position.constructor(l.x, l.y, l.z)
      const blk = b.blockAt(at)
      if (!blk || !STORES.test(blk.name)) return
      while (asked.length && Date.now() - asked[0].t > 10000) asked.shift()
      asked.push({ seq: p.sequence, at: [at.x, at.y, at.z], block: blk.name, also: otherHalf(blk), t: Date.now() })
    }
    // What is packed inside the shulker boxes and bundles among some stacks, in all: [[item id, count]].
    // The camera reads a stack's item and count but not its components, so this is told apart.
    function packedIn(stacks) {
      const totals = new Map()
      const walk = (stack, depth) => {
        for (const c of (stack && stack.components) || []) {
          if (c.type !== 'container' && c.type !== 'bundle_contents') continue
          const d = c.data
          const inner = Array.isArray(d) ? d : (d && (d.contents || d.items)) || []
          for (const x of inner) {
            if (!x || !x.itemCount) continue
            totals.set(x.itemId, (totals.get(x.itemId) || 0) + x.itemCount)
            if (depth < 3) walk(x, depth + 1)
          }
        }
      }
      for (const s of stacks) walk(s, 0)
      return totals.size ? [...totals] : undefined
    }
    function report() {
      if (!open || !open.slots) return
      clearTimeout(open.timer)
      open.timer = null
      let packed
      try {
        if (parsed && parsed.id === open.id) packed = packedIn(parsed.items.slice(0, open.slots.length))
      } catch {}
      send(T.CONTAINER, {
        t: Date.now(),
        at: open.at,
        also: open.also || undefined,
        block: open.block,
        dim: open.dim,
        menu: open.menu,
        title: open.title || undefined,
        size: open.size,
        slots: open.slots.map((s) => s.toString('hex')),
        packed
      })
    }
    function closeOpen() {
      if (open && open.timer) report()
      open = null
    }
    function gotItems(id, slots) {
      if (!open || open.id !== id) {
        early = { id, slots, t: Date.now() }
        return
      }
      // every window but a lectern's ends with the player's own 36 slots
      open.size = slots.length
      open.slots = slots.slice(0, slots.length > 36 ? slots.length - 36 : slots.length).map((s) => Buffer.from(s))
      report()
    }
    function gotSlot(id, i, slot) {
      if (!open || open.id !== id || !open.slots || i < 0 || i >= open.slots.length) return
      open.slots[i] = Buffer.from(slot)
      if (!open.timer) open.timer = setTimeout(report, 150)
    }
    function watchWindows(name, data) {
      if (name === 'acknowledge_player_digging') {
        while (asked.length && asked[0].seq <= data.sequenceId) asked.shift()
      } else if (name === 'open_window') {
        closeOpen()
        const ask = asked.shift()
        if (!ask) return
        open = {
          id: data.windowId,
          menu: data.inventoryType,
          title: plain(data.windowTitle),
          at: ask.at,
          also: ask.also,
          block: ask.block,
          dim: b.game && b.game.dimension,
          slots: null,
          timer: null
        }
        if (early && early.id === open.id && Date.now() - early.t < 2000) gotItems(early.id, early.slots)
        early = null
      } else if (name === 'window_items') {
        if (data.windowId !== 0) parsed = { id: data.windowId, items: data.items.slice() }
      } else if (name === 'set_slot') {
        if (parsed && data.windowId === parsed.id && data.slot >= 0) parsed.items[data.slot] = data.item
      } else if (name === 'close_window') {
        if (open && data.windowId === open.id) closeOpen()
      } else if (name === 'respawn' || name === 'login') {
        asked.length = 0
        closeOpen()
      }
    }
    const origWrite = client.write
    const tapWrite = function (name, params) {
      try {
        if (att === a && params) {
          if (name === 'block_place' && params.location) noteUse(params)
          else if (name === 'close_window' && open && params.windowId === open.id) closeOpen()
        }
      } catch (e) {
        L('container error', e.message)
      }
      return origWrite.apply(this, arguments)
    }
    client.write = tapWrite

    let last = ''
    a.sendPose = (force) => {
      const p = pose()
      const k = `${p.x},${p.y},${p.z},${p.yaw},${p.pitch},${p.onGround}`
      if (force || k !== last) {
        last = k
        const x = Buffer.allocUnsafe(33)
        x.writeDoubleBE(p.x, 0)
        x.writeDoubleBE(p.y, 8)
        x.writeDoubleBE(p.z, 16)
        x.writeFloatBE(p.yaw, 24)
        x.writeFloatBE(p.pitch, 28)
        x[32] = p.onGround ? 1 : 0
        send(T.POSE, x)
      }
    }
    let digKey = null
    const onTick = () => {
      try {
        if (!sock || !b.entity) return
        a.sendPose(false)
        const t = b.targetDigBlock
        const dk = t ? `${t.position.x},${t.position.y},${t.position.z}` : null
        if (dk !== digKey) {
          digKey = dk
          if (t) {
            let ms = 1000
            try {
              ms = b.digTime(t)
            } catch {}
            send(T.DIG, { x: t.position.x, y: t.position.y, z: t.position.z, ms })
          } else send(T.DIG, { end: true })
        }
      } catch (e) {
        L('tick error', e.message)
      }
    }
    b.on('physicsTick', onTick)

    const onMessage = (msg, position) => {
      try {
        if (position === 'chat' && sock && msg) send(T.CHAT, { json: msg.json, plain: msg.toString() })
      } catch {}
    }
    b.on('message', onMessage)

    const origSwing = b.swingArm
    b.swingArm = function (...x) {
      try {
        if (att === a) send(T.SWING, null)
      } catch {}
      return origSwing.apply(this, x)
    }

    // Exact server bytes of every player-inventory slot (window 0 numbering: 5-8 armor, 9-35 main,
    // 36-44 hotbar, 45 offhand). Other windows (chests, furnaces...) end with the 36 main+hotbar slots,
    // so those are mapped back too and the view never goes stale.
    const invRaw = new Map()
    const winSize = new Map()
    const mapSlot = (w, i) => {
      if (w === 0) return i
      const n = winSize.get(w)
      if (n == null || i < n - 36 || i >= n) return -1
      return 9 + (i - (n - 36))
    }
    function trackInventory(name, buf, live) {
      if (!buf) return
      try {
        let off = readVarInt(buf, 0).size
        if (name === 'set_slot') {
          const w = readVarInt(buf, off)
          off += w.size
          off += readVarInt(buf, off).size
          const slot = mapSlot(w.value, buf.readInt16BE(off))
          off += 2
          const i = buf.readInt16BE(off - 2)
          if (live && w.value !== 0) gotSlot(w.value, i, buf.subarray(off))
          if (slot < 0) return
          proto.read(buf, off, 'Slot')
          invRaw.set(slot, buf.subarray(off))
        } else if (name === 'window_items') {
          const w = readVarInt(buf, off)
          off += w.size
          off += readVarInt(buf, off).size
          const n = readVarInt(buf, off)
          off += n.size
          winSize.set(w.value, n.value)
          const all = []
          for (let i = 0; i < n.value; i++) {
            const sz = proto.read(buf, off, 'Slot').size
            const slot = mapSlot(w.value, i)
            if (slot >= 0) invRaw.set(slot, buf.subarray(off, off + sz))
            all.push(buf.subarray(off, off + sz))
            off += sz
          }
          if (live && w.value !== 0) gotItems(w.value, all)
        } else if (name === 'set_player_inventory') {
          const s = readVarInt(buf, off)
          off += s.size
          const i = s.value
          const slot = i < 9 ? 36 + i : i < 36 ? i : i <= 39 ? 8 - (i - 36) : i === 40 ? 45 : -1
          if (slot >= 0) {
            proto.read(buf, off, 'Slot')
            invRaw.set(slot, buf.subarray(off))
          }
        }
      } catch {}
    }
    for (const r of globalThis.rawLog) if (r.state === 'play') trackInventory(r.name, r.buf)
    let lastEquip = ''
    a.sendEquip = (force) => {
      if (!sock || !b.entity) return
      const hex = (s) => (invRaw.get(s) || Buffer.from([0])).toString('hex')
      const slots = [hex(36 + (b.quickBarSlot || 0)), hex(45), hex(8), hex(7), hex(6), hex(5)] // main, off, feet, legs, chest, head
      const k = slots.join('|')
      if (!force && k === lastEquip) return
      lastEquip = k
      send(T.EQUIP, { slots })
    }
    a.sendStatus = () => {
      if (!sock || !b.entity) return
      const inv = b.inventory ? b.inventory.items() : []
      const held = b.heldItem
      send(T.STATUS, {
        username: b.username,
        health: b.health,
        food: b.food,
        saturation: b.foodSaturation,
        xp: b.experience?.level ?? 0,
        dim: b.game?.dimension,
        x: b.entity.position.x,
        y: b.entity.position.y,
        z: b.entity.position.z,
        held: held ? held.displayName || held.name : null,
        heldId: held ? held.name : null,
        diamonds: inv.filter((i) => i.name === 'diamond').reduce((s, i) => s + i.count, 0),
        ping: b.player?.ping ?? null,
        players: Object.keys(b.players || {}).length,
        dig: !!b.targetDigBlock,
        doing: doing(b)
      })
    }
    const statusTimer = setInterval(() => {
      try {
        a.sendStatus()
      } catch (e) {
        L('status error', e.message)
      }
    }, 1000)
    let lastInv = ''
    a.sendInv = (force) => {
      if (!sock) return
      const slots = []
      for (let i = 0; i < 46; i++) slots.push((invRaw.get(i) || Buffer.from([0])).toString('hex'))
      const k = slots.join('|')
      if (!force && k === lastInv) return
      lastInv = k
      send(T.INV, { slots })
    }
    const equipTimer = setInterval(() => {
      try {
        a.sendEquip(false)
        a.sendInv(false)
      } catch {}
    }, 500)
    const onEnd = (reason) => {
      if (att === a) a.detach(typeof reason === 'string' ? reason : 'the bot disconnected')
    }
    b.once('end', onEnd)

    a.pose = () => {
      const e = b.entity
      return {
        x: e.position.x,
        y: e.position.y,
        z: e.position.z,
        yaw: conv.toNotchianYaw(e.yaw),
        pitch: conv.toNotchianPitch(e.pitch),
        onGround: !!e.onGround
      }
    }
    a.detach = (reason) => {
      client.off('packet', onPacket)
      b.off('physicsTick', onTick)
      b.off('message', onMessage)
      b.off('end', onEnd)
      if (b.swingArm !== origSwing) b.swingArm = origSwing
      if (client.write === tapWrite) client.write = origWrite
      if (open) clearTimeout(open.timer)
      clearInterval(statusTimer)
      clearInterval(equipTimer)
      if (att === a) {
        att = null
        if (sock) {
          live = true
          for (const f of queue) rawWrite(f)
          queue = []
          rawWrite(frame(T.OFFLINE, { reason }))
        }
        L('detached:', reason)
      }
    }
    L('attached to', b.username)
    if (sock) startStream()
  }
  function pose() {
    return att.pose()
  }

  // History (exact bytes from rawLog) then live packets. The boundary is exact: rawLog is appended in the
  // same synchronous emit as the 'packet' events we forward live.
  function startStream() {
    const s = sock
    if (!att) {
      live = true
      rawWrite(frame(T.OFFLINE, { reason: 'the bot is offline' }))
      return
    }
    live = false
    queue = []
    stamped = 0
    const a = att
    const b = a.bot
    const hist = globalThis.rawLog.slice()
    rawWrite(
      frame(T.HELLO, {
        v: 2,
        username: b.username,
        uuid: b.player?.uuid || a.client.uuid,
        entityId: b.entity.id,
        version: b.version
      })
    )
    let i = 0
    const step = () => {
      if (sock !== s || s.destroyed || att !== a) return
      let bytes = 0
      while (i < hist.length && bytes < HISTORY_SLICE) {
        const r = hist[i++]
        if (r.state !== 'configuration' && r.state !== 'play') continue
        const buf = fix(r.name, r.buf)
        if (!buf) continue
        if (r.t !== undefined && Math.floor(r.t / 1000) !== stamped) {
          stamped = Math.floor(r.t / 1000)
          rawWrite(timeFrame(r.t))
        }
        rawWrite(frame(r.state === 'play' ? T.PLAY : T.CONF, buf))
        bytes += buf.length
      }
      // History is paced by the reader: a long session's log is far larger than MAX_BACKLOG, and writing
      // it faster than the proxy takes it would only pile it up in memory until the proxy got dropped.
      if (i < hist.length) return s.writableNeedDrain ? s.once('drain', step) : setImmediate(step)
      rawWrite(frame(T.HISTORY_DONE, null))
      for (const f of queue) rawWrite(f)
      queue = []
      live = true
      stamped = 0 // the next live packet says what time it is
      a.sendPose(true)
      a.sendEquip(true)
      a.sendInv(true)
      a.sendStatus()
      L(`streamed ${hist.length} recorded packets to the proxy`)
    }
    setImmediate(step)
  }

  // What the bot is up to, in its owner's words: one short line for the lobby, or nothing.
  function doing(b) {
    if (typeof activity !== 'function') return undefined
    try {
      const line = activity(b)
      // cut by characters: half of a surrogate pair would make the whole frame unreadable
      return typeof line === 'string' && line.trim() ? Array.from(line.trim()).slice(0, 80).join('') : undefined
    } catch {
      return undefined
    }
  }

  function onRequest(type, body) {
    if (type !== R.SNAP_REQ) return
    const { req } = JSON.parse(body.toString())
    if (!att) return send(T.SNAP, { req, entities: [] })
    const b = att.bot
    const ents = []
    for (const e of Object.values(b.entities)) {
      if (!e || e === b.entity || !e.position) continue
      const yaw = conv.toNotchianYaw(e.yaw || 0)
      ents.push({
        id: e.id,
        x: e.position.x,
        y: e.position.y,
        z: e.position.z,
        yaw,
        pitch: conv.toNotchianPitch(e.pitch || 0),
        headYaw: e.headYaw != null ? conv.toNotchianYaw(e.headYaw) : yaw,
        onGround: !!e.onGround,
        uuid: e.uuid || null
      })
    }
    send(T.SNAP, { req, bot: b.entity ? pose() : null, entities: ents })
  }

  function onConnection(s) {
    if (sock) {
      try {
        sock.destroy()
      } catch {}
    }
    sock = s
    live = false
    queue = []
    s.setNoDelay(true)
    L('proxy connected')
    let inbuf = Buffer.alloc(0)
    s.on('data', (d) => {
      inbuf = Buffer.concat([inbuf, d])
      while (inbuf.length >= 5) {
        const len = inbuf.readUInt32BE(0)
        if (inbuf.length < 4 + len) break
        const type = inbuf[4]
        const body = inbuf.subarray(5, 4 + len)
        inbuf = inbuf.subarray(4 + len)
        try {
          onRequest(type, body)
        } catch (e) {
          L('request error', e.message)
        }
      }
    })
    s.on('error', () => {})
    s.on('close', () => {
      if (sock === s) {
        sock = null
        live = false
        queue = []
        L('proxy disconnected')
      }
    })
    startStream()
  }

  const server = net.createServer(onConnection)
  server.on('error', (e) => L('tap server error', e.message))
  server.listen(port, '127.0.0.1', () => L('tap listening on 127.0.0.1:' + port))

  // Follow the bot across reconnects: bot.js creates a new bot via mineflayer.createBot each time.
  if (!test) {
    if (!mineflayer.__specOrigCreateBot) mineflayer.__specOrigCreateBot = mineflayer.createBot
    const orig = mineflayer.__specOrigCreateBot
    mineflayer.createBot = function (...args) {
      const nb = orig.apply(this, args)
      try {
        nb.once('spawn', () => {
          try {
            globalThis.__specTap?.attach(nb)
          } catch (e) {
            L('attach failed', e.message)
          }
        })
      } catch {}
      return nb
    }
  }

  let closed = false
  function close() {
    if (closed) return
    closed = true
    if (att) att.detach('tap closed')
    if (!test && mineflayer.__specOrigCreateBot) mineflayer.createBot = mineflayer.__specOrigCreateBot
    try {
      sock?.destroy()
    } catch {}
    try {
      server.close()
    } catch {}
    if (globalThis[key] === api) delete globalThis[key]
    if (!test && globalThis.spec === api) delete globalThis.spec
  }
  const api = { close, attach, port }
  globalThis[key] = api
  attach(initialBot)
  return api
}
