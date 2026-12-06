/** Count matching items in the supplied slots. Pass inventory.items() to exclude the offhand. */
function countItems(items, match) {
  let total = 0
  for (const item of items) {
    if (item && (typeof match === 'string' ? item.name === match : match.test(item.name))) total += item.count
  }
  return total
}

/** Walk to a goal, releasing the pathfinder even when goto never settles after stop() on 26.3. */
async function gotoWithTimeout(bot, goal, ms = 60000) {
  let timer
  const timeout = new Promise((resolve, reject) => {
    timer = setTimeout(() => {
      try {
        bot.pathfinder.stop()
        bot.pathfinder.setGoal(null)
      } catch {
        // The socket may have closed while walking.
      }
      reject(new Error('goto timeout'))
    }, ms)
  })
  try {
    await Promise.race([bot.pathfinder.goto(goal), timeout])
  } finally {
    clearTimeout(timer)
  }
}

module.exports = { countItems, gotoWithTimeout }
