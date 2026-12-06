// Exercise data loading and packet compilation without constructing a bot, client or server.
const assert = require('node:assert/strict')
const { createSerializer, createDeserializer } = require('minecraft-protocol/src/transforms/serializer')
const version = '26.3'

assert.equal(require('minecraft-data')(version)?.version.version, 777, 'Regenerate the minecraft-data index')
assert.ok(require('mineflayer').testedVersions.includes(version))
assert.equal(typeof require('prismarine-chunk')(version), 'function')
for (const state of ['configuration', 'play']) {
  createSerializer({ state, version, isServer: false })
  createDeserializer({ state, version, isServer: false })
}
for (const name of ['climbUsingJump', 'proportionalLiquidGravity']) {
  const feature = require('prismarine-physics/lib/features.json').find(entry => entry.name === name)
  assert.ok(feature.versions.includes(version), name)
}
require('../viewer')
console.log('Loaded the 26.3 stack, compiled packet codecs and resolved the browser viewer.')
