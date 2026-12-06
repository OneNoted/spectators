const fs = require('node:fs')
const path = require('node:path')
const { spawnSync } = require('node:child_process')

const root = path.resolve(__dirname, '..')
const ignored = new Set(['.git', 'node_modules', 'deps', 'target', 'auth-cache', 'relay', 'data', 'shots'])
const parameters = ['bot', 'H', 'Vec3', 'mcData', 'goals', 'log', 'sleep']
const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor
let checked = 0

function checkDirectory(dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name)
    if (entry.isDirectory()) {
      if (!ignored.has(entry.name)) checkDirectory(file)
    } else if (entry.isFile() && /\.[cm]?js$/.test(entry.name)) {
      if (/^(?:scripts\/job-[^/]+|examples\/.+)\.js$/.test(path.relative(root, file))) {
        try {
          new AsyncFunction(...parameters, fs.readFileSync(file, 'utf8'))
        } catch (error) {
          throw new SyntaxError(`${file}: ${error.message}`, { cause: error })
        }
      } else {
        const result = spawnSync(process.execPath, ['--check', file], { stdio: 'inherit' })
        if (result.error) throw result.error
        if (result.status !== 0) process.exit(result.status ?? 1)
      }
      checked++
    }
  }
}

checkDirectory(root)
console.log(`Syntax checked ${checked} JavaScript files`)
