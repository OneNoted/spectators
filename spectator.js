// Compatibility shim: the tap now lives in spectator/feeders/mineflayer.js (part of mcspectate).
const path = require.resolve('./spectator/feeders/mineflayer.js')
delete require.cache[path]
module.exports = require(path)
