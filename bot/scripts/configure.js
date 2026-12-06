const fs = require('node:fs')
const path = require('node:path')
const { createInterface } = require('node:readline/promises')
const { parseConfig } = require('../config')

async function configure() {
  const file = path.resolve(__dirname, '../config.json')
  if (fs.existsSync(file)) return
  if (!process.stdin.isTTY || !process.stdout.isTTY) {
    console.log('For first login, copy config.example.json to config.json or set MC_HOST and MC_USERNAME.')
    return
  }
  const terminal = createInterface({ input: process.stdin, output: process.stdout })
  try {
    const ask = async (label, fallback) => (await terminal.question(`${label} [${fallback}]: `)).trim() || fallback
    const host = await ask('Minecraft host', 'localhost')
    const port = Number(await ask('Minecraft port', '25565'))
    const username = await ask('Minecraft username or Microsoft sign-in identifier', 'survival-bot')
    const auth = await ask('Authentication (microsoft/offline)', 'microsoft')
    const settings = { server: { host, port }, username, auth }
    parseConfig(settings, {})
    fs.writeFileSync(file, JSON.stringify(settings, null, 2) + '\n', { flag: 'wx', mode: 0o600 })
    console.log('Saved config.json')
  } finally {
    terminal.close()
  }
}

configure().catch((error) => {
  console.error(error.message)
  process.exitCode = 1
})
