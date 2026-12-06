const fs = require('node:fs')
const path = require('node:path')
const defaults = require('./config.example.json')

function object(value, name) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new Error(`${name} must be an object`)
  }
}

function options(defaults, overrides, name) {
  object(overrides, name)
  for (const key of Object.keys(overrides)) {
    if (!Object.hasOwn(defaults, key)) throw new Error(`Unknown option ${name}.${key}`)
  }
  return { ...defaults, ...overrides }
}

/** Validate deployment settings and apply environment overrides without touching the network. */
function parseConfig(input, env = process.env) {
  const config = options(defaults, input, 'config')
  config.server = options(defaults.server, config.server, 'server')
  config.world = options(defaults.world, config.world, 'world')

  if (env.MC_HOST !== undefined) config.server.host = env.MC_HOST
  if (env.MC_PORT !== undefined) config.server.port = Number(env.MC_PORT)
  if (env.MC_USERNAME !== undefined) config.username = env.MC_USERNAME
  if (env.MC_AUTH !== undefined) config.auth = env.MC_AUTH
  if (!['microsoft', 'offline'].includes(config.auth)) throw new Error('auth must be microsoft or offline')
  for (const [name, value] of [
    ['server.host', config.server.host],
    ['username', config.username]
  ]) {
    if (typeof value !== 'string' || !value.trim()) throw new Error(`${name} must be a non-empty string`)
  }
  if (!Number.isInteger(config.server.port) || config.server.port < 1 || config.server.port > 65535) {
    throw new Error('server.port must be between 1 and 65535')
  }
  if (typeof config.displayName !== 'string') throw new Error('displayName must be a string')
  for (const name of ['base', 'spawnerCenter', 'lightCenter', 'home']) {
    const pos = config.world[name]
    if (pos === null) continue
    if (!Array.isArray(pos) || pos.length !== 3 || !pos.every(Number.isSafeInteger)) {
      throw new Error(`world.${name} must contain three integer block coordinates`)
    }
  }
  if (!Number.isSafeInteger(config.world.caveMinY)) throw new Error('world.caveMinY must be an integer')
  const farm = config.world.farm
  if (farm !== null) {
    object(farm, 'world.farm')
    if (![farm.x0, farm.z0, farm.G, farm.size].every(Number.isSafeInteger) || farm.size < 3) {
      throw new Error('world.farm requires integer x0, z0, G and size (at least 3)')
    }
    if (farm.chest != null && ![farm.chest.x, farm.chest.y, farm.chest.z].every(Number.isSafeInteger)) {
      throw new Error('world.farm.chest requires integer x, y and z')
    }
  }
  return config
}

function loadConfig(file = path.join(__dirname, 'config.json')) {
  if (!fs.existsSync(file) && !(process.env.MC_HOST && process.env.MC_USERNAME)) {
    throw new Error('Run setup, copy config.example.json to config.json, or set MC_HOST and MC_USERNAME.')
  }
  return parseConfig(fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, 'utf8')) : {})
}

module.exports = { loadConfig, parseConfig }
