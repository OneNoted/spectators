const fs = require('node:fs')

const file = require.resolve('prismarine-physics/lib/features.json')
const features = JSON.parse(fs.readFileSync(file, 'utf8'))
for (const name of ['proportionalLiquidGravity', 'climbUsingJump']) {
  const feature = features.find((entry) => entry.name === name)
  if (!feature) throw new Error(`Missing physics feature: ${name}`)
  for (const version of ['26.2', '26.3']) {
    if (!feature.versions.includes(version)) feature.versions.push(version)
  }
}
fs.writeFileSync(file, JSON.stringify(features, null, 2) + '\n')
