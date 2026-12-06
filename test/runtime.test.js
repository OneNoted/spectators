const assert = require('node:assert/strict')
const { EventEmitter } = require('node:events')
const test = require('node:test')
const { parseConfig } = require('../config')
const { countItems, gotoWithTimeout } = require('../scripts/primitives')
const installGuards = require('../scripts/guards')

test('a minimal config leaves every landmark to the live world', () => {
  const input = { server: { host: 'localhost' }, username: 'test-player' }
  const first = parseConfig(input, { MC_PORT: '25570', MC_AUTH: 'offline' })
  assert.equal(first.server.port, 25570)
  assert.equal(first.auth, 'offline')
  assert.equal(first.world.home, null)
  assert.equal(first.world.farm, null)
  assert.equal(parseConfig(input, {}).server.port, 25565)
  assert.throws(() => parseConfig(input, { MC_PORT: '-1' }), /server.port/)
  assert.throws(() => parseConfig({ world: { base: [1, 2] } }, {}), /world.base/)
})

test('inventory counts preserve the distinction between ordinary slots and the offhand', () => {
  const slots = [{ name: 'torch', count: 2 }, null, { name: 'torch', count: 3 }]
  assert.equal(countItems(slots.slice(0, 2), 'torch'), 2)
  assert.equal(countItems(slots, /^torch$/), 5)
})

test('a stalled path stops and releases the active goal', async () => {
  const calls = []
  const pathfinder = {
    goto: () => new Promise(() => {}),
    stop: () => calls.push('stop'),
    setGoal: (goal) => calls.push(goal)
  }
  await assert.rejects(gotoWithTimeout({ pathfinder }, {}, 5), /goto timeout/)
  assert.deepEqual(calls, ['stop', null])
})

test('an equip can click inside its hand turn while a concurrent click waits', async (t) => {
  t.mock.method(globalThis, 'setInterval', () => ({ unref() {} }))
  const bot = new EventEmitter()
  bot._client = new EventEmitter()
  bot.pathfinder = { movements: {} }
  const events = []
  bot.clickWindow = async (slot) => {
    events.push(slot)
  }
  bot.equip = async () => {
    events.push('equip')
    await new Promise((resolve) => setImmediate(resolve))
    await bot.clickWindow(1)
    events.push('equipped')
  }

  installGuards(bot, {}, () => {})
  await Promise.all([bot.equip(), bot.clickWindow(2)])
  assert.deepEqual(events, ['equip', 1, 'equipped', 2])
  bot._client.ended = true
  await assert.rejects(bot.clickWindow(3), /disconnected/)
})
