// Run against the local, offline fixture described in TESTING.md.
const assert = require('node:assert/strict')
const { createHash } = require('node:crypto')
const protocol = require('../../../bot/node_modules/minecraft-protocol')
const data = require('../../../bot/node_modules/minecraft-data')('26.3')
const client = protocol.createClient({
  host: '127.0.0.1', port: 35566, version: '26.3', auth: 'offline', username: 'CameraViewer'
})
const uuid = createHash('md5').update('OfflinePlayer:FabricSubject').digest()
uuid[6] = (uuid[6] & 15) | 48
uuid[8] = (uuid[8] & 63) | 128
let chunks = 0
let subject
let requested = false
let passed = false
const deadline = setTimeout(() => {
  console.error('Timed out', { chunks, subject, requested })
  process.exit(1)
}, 25000)
function checkWorld() {
  if (!chunks || subject === undefined || requested) return
  requested = true
  console.log('Received terrain and subject entity', subject)
  client.chat('/inv')
}
client.on('map_chunk', packet => {
  assert.ok(packet.chunkData.length)
  chunks++
  checkWorld()
})
client.on('spawn_entity', packet => {
  if (packet.objectUUID.replaceAll('-', '') !== uuid.toString('hex')) return
  assert.equal(packet.type, data.entitiesByName.player.id)
  subject = packet.entityId
  checkWorld()
})
client.on('position', packet => client.write('teleport_confirm', { teleportId: packet.teleportId }))
client.on('window_items', packet => {
  if (packet.windowId !== 1) return
  assert.equal(packet.items[0].itemId, data.itemsByName.diamond_helmet.id)
  const diamonds = packet.items[36]
  assert.equal(diamonds.itemId, data.itemsByName.diamond.id)
  assert.equal(diamonds.itemCount, 7)
  assert.ok(JSON.stringify(diamonds.components).includes('Spectator test'))
  console.log('Received', chunks, 'chunks, diamond helmet and 7 custom-named diamonds in the first hotbar slot')
  passed = true
  clearTimeout(deadline)
  client.end()
})
client.on('error', err => { throw err })
client.on('end', reason => { if (!passed) throw Error(String(reason)) })
