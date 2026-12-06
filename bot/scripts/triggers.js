// Chat/world triggers. Auto-loaded on connect.
//  - Someone tries to sleep at night -> disconnect (bot.js reconnects ~20s later) so the bot doesn't block the night skip
//  - "./lobby" in chat               -> same (manual override)
/** Install the chat, sleep-pose and action-bar listeners that let other players skip the night. */
module.exports = (bot, mcData, log) => {
  const note = (m) => log('[trigger] ' + m)
  if (globalThis.__triggerHandler) bot.removeListener('messagestr', globalThis.__triggerHandler)
  if (globalThis.__sleepWatch) clearInterval(globalThis.__sleepWatch)
  let busy = false
  let lastCycle = 0
  // Leave the server so the bot doesn't block the night skip; bot.js reconnects ~20s after a normal disconnect.
  // (/lobby only "Triggers" a scoreboard on this server and doesn't move the bot.)
  async function awayCycle(why) {
    if (busy || bot._client.ended) return
    if (Date.now() - (globalThis.lastSleepLeave || 0) < 45000) return // cooldown survives the reconnect
    busy = true
    globalThis.lastSleepLeave = Date.now()
    lastCycle = Date.now()
    note(`${why} -> leaving so they can sleep; back in ~20s`)
    try {
      globalThis.F?.stop?.()
    } catch {}
    try {
      bot.pathfinder.setGoal(null)
      bot.clearControlStates()
    } catch {}
    bot.quit('leaving so others can sleep')
  }
  const night = () => {
    const t = bot.time?.timeOfDay ?? 0
    return t >= 12542 && t <= 23460
  }
  // 1) action bar "X/Y players sleeping" and the "./lobby" chat trigger
  const handler = (msg, position) => {
    if (position === 'game_info') {
      if (/sleeping/i.test(msg) && night()) awayCycle(`sleep: "${msg.slice(0, 60)}"`)
      return
    }
    if (/(^|[\s>:])\.\/lobby(\s|$)/i.test(msg)) awayCycle(`./lobby in chat: "${msg.slice(0, 60)}"`)
  }
  globalThis.__triggerHandler = handler
  bot.on('messagestr', handler)
  // 2) a player's pose switched to sleeping (metadata index 6 = pose; SLEEPING = 2)
  globalThis.__sleepWatch = setInterval(() => {
    if (busy || !bot.entity || bot._client.ended || !night() || Date.now() - lastCycle < 20000) return
    const sleeper = Object.values(bot.entities).find(
      (e) => e.type === 'player' && e !== bot.entity && (e.metadata?.[6] === 2 || e.metadata?.[6] === 'sleeping')
    )
    if (sleeper) awayCycle(`${sleeper.username || 'a player'} is in bed`)
  }, 1000)
  return ['sleep -> /lobby 30s -> /back', './lobby']
}
