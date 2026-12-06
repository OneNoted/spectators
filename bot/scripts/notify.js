// Discord notifier (Hypixel-player style). Webhook URL lives in notify.json (chmod 600), never in code/logs.
//   N.say(text, { force }) -> posts at most one message per minute (drops extras unless force)
const fs = require('fs')
const path = require('path')
/** Install N.say for rate-limited status messages and N.reply for quoted replies. Discord delivery requires a configured webhook. */
module.exports = (bot, mcData, log) => {
  const name = bot.settingsConfig.displayName || bot.username
  let url = null
  try {
    url = JSON.parse(fs.readFileSync(path.join(__dirname, '..', 'notify.json'), 'utf8')).webhook
  } catch {}
  let last = 0
  const queue = []
  async function post(content) {
    if (!url) return { skipped: true }
    try {
      const r = await fetch(url, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          username: `${name} (bot)`,
          content: content.slice(0, 1900),
          allowed_mentions: { parse: [] }
        })
      })
      return { ok: r.ok, status: r.status }
    } catch (e) {
      return { ok: false, error: e.message }
    }
  }
  const recent = (globalThis.__notifyRecent = globalThis.__notifyRecent || new Map())
  async function say(text, { force = false } = {}) {
    const now = Date.now()
    if (recent.has(text) && now - recent.get(text) < 300000) return { skipped: 'duplicate within 5 min' }
    recent.set(text, now)
    if (!force && now - last < 60000) {
      queue.push(text)
      if (queue.length > 3) queue.shift()
      return { queued: true }
    }
    last = now
    // also say it in game chat (no emoji there; keep it one short line)
    try {
      if (bot.entity && !bot._client.ended) {
        const line = text
          .replace(/[\u{1F000}-\u{1FFFF}\u{2600}-\u{27BF}]|\uFE0F/gu, '')
          .replace(/\s+/g, ' ')
          .trim()
          .slice(0, 240)
        if (line) (bot.__rawChat || bot.chat)(line)
      }
    } catch {}
    const r = await post(text)
    if (url) log(`[notify] ${r.ok ? 'posted' : 'FAILED ' + (r.error || r.status)}: ${text.slice(0, 80)}`)
    return r
  }
  // flush the newest queued message once a minute
  if (globalThis.__notifyFlush) clearInterval(globalThis.__notifyFlush)
  globalThis.__notifyFlush = setInterval(() => {
    if (queue.length && Date.now() - last >= 60000) {
      const t = queue.pop()
      queue.length = 0
      say(t)
    }
  }, 15000)
  // mirror ALL chat to Discord: everything the bot says (non-commands) and what players say in game chat
  if (!bot.__rawChat) bot.__rawChat = bot.chat.bind(bot)
  bot.chat = (msg) => {
    bot.__rawChat(msg)
    if (typeof msg === 'string' && !msg.startsWith('/')) post(`💬 **${name}:** ${msg}`).catch?.(() => {})
  }
  if (globalThis.__chatMirror) bot.removeListener('chat', globalThis.__chatMirror)
  globalThis.__chatMirror = (username, message) => {
    if (username && username !== bot.username) post(`🗨️ **${username}:** ${message}`)
  }
  bot.on('chat', globalThis.__chatMirror)
  // reply in game + show what we're replying to on Discord (quoted)
  function reply(user, quoted, text) {
    try {
      bot.__rawChat(text)
    } catch {}
    return post(`> **${user}:** ${String(quoted).slice(0, 300)}\n💬 **${name}:** ${text}`)
  }
  globalThis.N = { say, reply }
  return ['say']
}
