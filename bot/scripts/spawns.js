// Hostile spawn tracker. Records where hostile mobs first appear close to the bot (likely real spawns,
// not mobs walking in from beyond tracking range) into spawns.json. Auto-loaded on connect.
//   S2.list({ sinceMin, near, radius }) -> records;  S2.hotspots(cell=6) -> clustered counts
const fs = require('fs')
const path = require('path')
/** Install S2.list for recent sightings and S2.hotspots for clustered counts. S2.file names the persistent log. */
module.exports = (bot) => {
  const FILE = path.join(__dirname, '..', 'spawns.json')
  const load = () => {
    try {
      return JSON.parse(fs.readFileSync(FILE, 'utf8'))
    } catch {
      return []
    }
  }
  let recs = load()
  if (globalThis.__spawnHandler) bot.removeListener('entitySpawn', globalThis.__spawnHandler)
  const handler = (e) => {
    if (e.type !== 'hostile' || !bot.entity) return
    const d = e.position.distanceTo(bot.entity.position)
    if (d > 48) return // appearing farther out is likely just entering tracking range
    const b = bot.blockAt(e.position.floored().offset(0, -1, 0))
    recs.push({
      t: Date.now(),
      name: e.name,
      x: Math.floor(e.position.x),
      y: Math.floor(e.position.y),
      z: Math.floor(e.position.z),
      d: Math.round(d),
      on: b?.name || null,
      surface: b ? bot.blockAt(e.position.floored().offset(0, 1, 0))?.name === 'air' : null
    })
    if (recs.length > 5000) recs = recs.slice(-4000)
    try {
      fs.writeFileSync(FILE, JSON.stringify(recs))
    } catch {}
  }
  globalThis.__spawnHandler = handler
  bot.on('entitySpawn', handler)
  const list = ({ sinceMin = 1e9, near = null, radius = 1e9 } = {}) =>
    recs.filter(
      (r) => Date.now() - r.t < sinceMin * 60000 && (!near || Math.hypot(r.x - near.x, r.z - near.z) <= radius)
    )
  const hotspots = (cell = 6, opts = {}) => {
    const m = {}
    for (const r of list(opts)) {
      const k = `${Math.floor(r.x / cell) * cell},${Math.floor(r.y / 4) * 4},${Math.floor(r.z / cell) * cell}`
      m[k] = (m[k] || 0) + 1
    }
    return Object.entries(m).sort((a, b) => b[1] - a[1])
  }
  globalThis.S2 = { list, hotspots, file: FILE }
  // show recent spawns on every map
  globalThis.mapMarkersFn = () =>
    list({ sinceMin: 30 }).map((r) => ({ x: r.x + 0.5, z: r.z + 0.5, color: [255, 60, 200] }))
  return { tracking: true, records: recs.length }
}
