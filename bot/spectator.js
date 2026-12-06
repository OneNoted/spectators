// Compatibility shim: the tap lives in ../feeders/mineflayer.js (part of the spectators server).
const path = require.resolve('../feeders/mineflayer.js')
delete require.cache[path]
module.exports = require(path)
