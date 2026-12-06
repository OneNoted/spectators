// Live 3D viewer for the bot (prismarine-viewer), served on 127.0.0.1:3008.
// prismarine-viewer only ships assets up to 1.21.4, so every 26.3 block state is
// translated to the 1.21.4 state with the same block name + properties.
const path = require('path')
const { createRequire } = require('module')
const vreq = createRequire(path.join(__dirname, 'deps/viewer/package.json'))
const { WorldView } = vreq('prismarine-viewer/viewer/lib/worldView')
const { setupRoutes } = vreq('prismarine-viewer/lib/common')
const express = vreq('express')
const { Vec3 } = require('vec3')

const VIEW_VERSION = '1.21.4'

function stateTable(blocks) {
  // state id -> { name, props }, using the vanilla ordering (last property varies fastest)
  const out = new Map()
  for (const b of blocks) {
    const states = b.states || []
    const sizes = states.map((s) => s.num_values ?? s.values?.length ?? 2)
    for (let id = b.minStateId; id <= b.maxStateId; id++) {
      let off = id - b.minStateId
      const props = {}
      for (let i = states.length - 1; i >= 0; i--) {
        const s = states[i]
        const n = sizes[i]
        const idx = off % n
        off = Math.floor(off / n)
        props[s.name] = s.type === 'bool' ? String(idx === 0) : String(s.values ? s.values[idx] : idx)
      }
      out.set(id, { name: b.name, props, block: b })
    }
  }
  return out
}

function buildMap(srcData, dstData) {
  const src = stateTable(srcData.blocksArray)
  const dstByName = dstData.blocksByName
  const dstTable = stateTable(dstData.blocksArray)
  const dstKey = new Map()
  for (const [id, s] of dstTable) dstKey.set(s.name + JSON.stringify(Object.entries(s.props).sort()), id)
  const stone = dstByName.stone.defaultState
  const maxId = Math.max(...src.keys())
  const map = new Uint32Array(maxId + 1)
  let exact = 0
  let fallback = 0
  // 26.2/26.3 blocks the 1.21.4 assets lack -> closest look-alike
  const lookalike = (n) =>
    [
      n.replace(/poplar/, 'oak').replace(/^(red|orange|yellow)_oak_leaves$/, 'oak_leaves'),
      n.replace(/_wool_(stairs|slab)$/, '_wool'),
      n
        .replace(/^(waxed_)?((exposed|weathered|oxidized)_)?copper_(torch|wall_torch|lantern)$/, '$4')
        .replace(/^(waxed_)?((exposed|weathered|oxidized)_)?copper_(bars|chain)$/, 'iron_$4'),
      n.replace(/^.*_shelf$/, 'bookshelf'),
      /^(bush|red_shrub|short_dry_grass|tall_dry_grass|cactus_flower|golden_dandelion)$/.test(n)
        ? 'short_grass'
        : n,
      n.replace(/^straw_bed$/, 'yellow_bed')
    ].find((c) => c !== n && dstByName[c])
  for (const [id, s] of src) {
    const props = JSON.stringify(Object.entries(s.props).sort())
    const alt = !dstByName[s.name] && lookalike(s.name)
    const k = dstKey.get(s.name + props) ?? (alt ? dstKey.get(alt + props) : undefined)
    if (k !== undefined) {
      map[id] = k
      exact++
    } else if (dstByName[s.name] || alt) {
      map[id] = dstByName[s.name || alt]?.defaultState ?? dstByName[alt].defaultState
      fallback++
    } else map[id] = s.block.boundingBox === 'empty' ? 0 : stone
  }
  return { map, exact, fallback, total: src.size }
}

/** Serve translated chunks and entity updates on loopback. Call close() when the session ends. */
module.exports = function startViewer(bot, { port = 3008, viewDistance = 5, log = console.log } = {}) {
  const srcData = require('minecraft-data')(bot.version)
  const dstData = vreq('minecraft-data')(VIEW_VERSION)
  const { map, exact, fallback, total } = buildMap(srcData, dstData)
  log(`viewer: state map ${exact} exact, ${fallback} default-state, ${total - exact - fallback} unknown->stone`)
  const ViewChunk = vreq('prismarine-chunk')(VIEW_VERSION)
  const tr = (id) => map[id] ?? 1

  const minY = bot.game.minY ?? -64
  const height = bot.game.height ?? 384
  function translateColumn(col) {
    const out = new ViewChunk({ minY, worldHeight: height })
    const p = new Vec3(0, 0, 0)
    for (let sy = 0; sy < height / 16; sy++) {
      const section = col.sections?.[sy]
      if (section && section.solidBlockCount === 0) continue
      for (let y = 0; y < 16; y++) {
        p.y = minY + sy * 16 + y
        for (let x = 0; x < 16; x++) {
          p.x = x
          for (let z = 0; z < 16; z++) {
            p.z = z
            const s = col.getBlockStateId(p)
            if (s) out.setBlockStateId(p, tr(s))
            out.setSkyLight(p, col.getSkyLight(p))
            out.setBlockLight(p, col.getBlockLight(p))
          }
        }
      }
    }
    return out
  }

  const world = {
    async getColumnAt(pos) {
      const col = bot.world.getColumnAt(pos)
      return col ? translateColumn(col) : null
    },
    raycast: () => null
  }

  class TranslatingWorldView extends WorldView {
    listenToBot(b) {
      super.listenToBot(b)
      const l = this.listeners[b.username]
      b.removeListener('blockUpdate', l.blockUpdate)
      l.blockUpdate = (oldBlock, newBlock) =>
        this.emitter.emit('blockUpdate', { pos: oldBlock.position, stateId: tr(newBlock.stateId) })
      b.on('blockUpdate', l.blockUpdate)
    }
  }

  const app = express()
  const http = require('http').createServer(app)
  const io = vreq('socket.io')(http)
  setupRoutes(app, '')
  const sockets = []
  io.on('connection', (socket) => {
    socket.emit('version', VIEW_VERSION)
    sockets.push(socket)
    const wv = new TranslatingWorldView(world, viewDistance, bot.entity.position, socket)
    wv.init(bot.entity.position)
    const firstPerson = socket.handshake.query.view !== 'third'
    const onMove = () => {
      const packet = { pos: bot.entity.position, yaw: bot.entity.yaw, addMesh: true }
      if (firstPerson) packet.pitch = bot.entity.pitch
      socket.emit('position', packet)
      wv.updatePosition(bot.entity.position)
    }
    onMove()
    bot.on('move', onMove)
    wv.listenToBot(bot)
    socket.on('disconnect', () => {
      bot.removeListener('move', onMove)
      wv.removeListenersFromBot(bot)
      sockets.splice(sockets.indexOf(socket), 1)
    })
  })
  http.listen(port, '127.0.0.1', () => log(`viewer on http://127.0.0.1:${port}`))
  return {
    close() {
      http.close()
      sockets.forEach((s) => s.disconnect())
    }
  }
}
