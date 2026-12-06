// Job runner + watchdog. Auto-loaded on connect.
//   J.run(name, async ctx => { ... }, { stallMs }) -> starts immediately, returns { started }
//     ctx.step(label)        current step (logged when it changes)
//     ctx.ok(note?)          a unit of real progress (placed/dug/reached)
//     ctx.fail(reason)       a failed attempt; fail-fast: 5 in a row or >60% of the last 10 -> abort
//     ctx.check()            throws if aborted (call in loops); ctx.wait(ms) sleeps with checks
//     ctx.result = {...}     reported at the end
//   J.stop(), J.status()
// Log lines for the monitor: [job] start/done/abort, [watchdog] FAILING|STALL|STUCK|LOWHP, [status] heartbeat every 30s.
/** Install J. run starts one watched task, runFile records an eval body for reconnect, status reports progress and stop cancels the task. */
module.exports = (bot, mcData, log) => {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
  class Aborted extends Error {}
  // a job from a previous session holds the old (dead) bot object: kill it so it can't act or raise alerts
  try {
    if (globalThis.job && !globalThis.job.done) {
      globalThis.job.abort('new session (module reloaded)', 'STOP')
    }
  } catch {}
  let cur = null
  const fmt = (p) => (p ? `${Math.floor(p.x)},${Math.floor(p.y)},${Math.floor(p.z)}` : '?')
  const fs = require('fs')
  const path = require('path')
  const RESUME = path.join(__dirname, '..', 'jobs-resume.json')
  // J.runFile(file, prelude): run an eval-body script that calls J.run(...); remembered on disk until it finishes,
  // and re-run automatically after a reconnect (sleep-leave, duplicate login, emergency logout).
  let launching = false
  async function runFile(file, prelude = '') {
    if (bot._client.ended) return { error: 'disconnected' }
    if (launching || (cur && !cur.done)) return { error: 'a job is already running' }
    const filename = path.resolve(__dirname, '..', file)
    const code = prelude + '\n' + fs.readFileSync(filename, 'utf8')
    launching = true
    try {
      fs.writeFileSync(RESUME + '.tmp', JSON.stringify({ file, prelude, at: Date.now() }))
      fs.renameSync(RESUME + '.tmp', RESUME)
      return await fetch('http://127.0.0.1:3007/cmd', { method: 'POST', body: 'js ' + code })
        .then(response => response.json())
        .catch(error => ({ error: error.message }))
    } finally {
      launching = false
    }
  }
  function clearResume() {
    clearTimeout(globalThis.__resumeTimer)
    try {
      fs.unlinkSync(RESUME)
    } catch {}
  }
  function run(name, fn, { stallMs = 60000, moveMs = 45000 } = {}) {
    if (cur && !cur.done) return { error: `busy with ${cur.name}` }
    const ctx = {
      name,
      stepLabel: 'start',
      okN: 0,
      failN: 0,
      recent: [],
      reasons: {},
      aborted: false,
      abortWhy: null,
      done: false,
      started: Date.now(),
      lastProgress: Date.now(),
      lastPos: bot.entity?.position?.clone(),
      lastMove: Date.now(),
      stallMs,
      moveMs,
      result: {},
      travelling: false,
      step(label, { travelling = false } = {}) {
        if (label !== this.stepLabel) log(`[job] ${name}: ${label}`)
        this.stepLabel = label
        this.travelling = travelling
        this.lastProgress = Date.now()
      },
      ok(note) {
        this.okN++
        this.recent.push(1)
        if (this.recent.length > 10) this.recent.shift()
        this.lastProgress = Date.now()
        if (note) log(`[job] ${name}: ok ${note}`)
      },
      fail(reason) {
        // a fight (the combat reflex owns movement + interrupts tunnelling) is not the job failing: don't count it
        if (globalThis.combat || Date.now() - (globalThis.combatEnded || 0) < 4000) {
          log(`[job] ${name}: (${reason} during combat, not counted)`)
          return
        }
        this.failN++
        this.recent.push(0)
        if (this.recent.length > 10) this.recent.shift()
        this.reasons[reason] = (this.reasons[reason] || 0) + 1
        const streak = (() => {
          let s = 0
          for (let i = this.recent.length - 1; i >= 0 && this.recent[i] === 0; i--) s++
          return s
        })()
        const rate = this.recent.filter((x) => x === 0).length / this.recent.length
        if (streak >= 5 || (this.recent.length >= 10 && rate > 0.6))
          this.abort(
            `failing: ${streak} in a row, ${(rate * 100) | 0}% of last ${this.recent.length}; top reasons ${JSON.stringify(
              Object.entries(this.reasons)
                .sort((a, b) => b[1] - a[1])
                .slice(0, 3)
            )}`,
            'FAILING'
          )
      },
      abort(why, tag = 'ABORT') {
        if (this.aborted) return
        this.aborted = true
        this.abortWhy = why
        log(`[watchdog] ${tag} ${name}: ${why}`)
        try {
          bot.pathfinder.setGoal(null)
          bot.clearControlStates()
          globalThis.abortTunnel = true
        } catch {}
      },
      check() {
        if (this.aborted) throw new Aborted(this.abortWhy)
      },
      async calm(maxMs = 60000) {
        const t = Date.now()
        while (
          (globalThis.combat || Date.now() - (globalThis.combatEnded || 0) < 2000) &&
          Date.now() - t < maxMs
        ) {
          this.check()
          this.lastProgress = Date.now()
          await sleep(500)
        }
      },
      async wait(ms) {
        const end = Date.now() + ms
        while (Date.now() < end) {
          this.check()
          await sleep(Math.min(500, end - Date.now()))
        }
      }
    }
    cur = ctx
    globalThis.job = ctx
    globalThis.abortTunnel = false
    log(`[job] start ${name}`)
    try {
      globalThis.N?.say?.(globalThis.jobBlurb?.[name]?.start || `Starting ${name}.`)
    } catch {}
    ;(async () => {
      try {
        await fn(ctx)
        ctx.check() // disconnected or superseded jobs must leave the resume record intact
        clearResume()
        try {
          globalThis.N?.say?.(globalThis.jobBlurb?.[name]?.done?.(ctx) || `Finished ${name} (${ctx.okN} steps).`)
        } catch {}
        log(
          `[job] done ${name}: ok ${ctx.okN}, failed ${ctx.failN}, ${((Date.now() - ctx.started) / 1000) | 0}s ${JSON.stringify(ctx.result).slice(0, 300)}`
        )
      } catch (e) {
        if (!bot._client.ended && /stopped by request|failing/.test(e.message)) clearResume() // deliberate stop / fail-fast: don't resume
        log(
          `[job] ${e instanceof Aborted ? 'aborted' : 'ERROR'} ${name}: ${e.message.slice(0, 200)} | ok ${ctx.okN}, failed ${ctx.failN} ${JSON.stringify(ctx.result).slice(0, 200)}`
        )
      } finally {
        ctx.done = true
        if (globalThis.job === ctx) {
          globalThis.abortTunnel = false
          try {
            bot.pathfinder.setGoal(null)
            bot.clearControlStates()
          } catch {}
        }
      }
    })()
    return { started: name }
  }
  // a disconnect ends the job right away (it would otherwise keep 'acting' on a dead connection until the next load);
  // the resume record stays, so it picks up again after the reconnect
  if (globalThis.__jobEndHook) {
    try {
      globalThis.__jobEndHook.bot.removeListener('end', globalThis.__jobEndHook.fn)
    } catch {}
  }
  globalThis.__jobEndHook = {
    bot,
    fn: () => {
      try {
        if (cur && !cur.done) cur.abort('disconnected', 'STOP')
      } catch {}
    }
  }
  bot.on('end', globalThis.__jobEndHook.fn)
  // watchdog + heartbeat
  if (globalThis.__jobWatch) clearInterval(globalThis.__jobWatch)
  let lastBeat = 0
  globalThis.__jobWatch = setInterval(() => {
    const c = cur
    if (!c || c.done || !bot.entity) return
    const now = Date.now()
    const p = bot.entity.position
    if (c.lastPos && p.distanceTo(c.lastPos) > 1) {
      c.lastPos = p.clone()
      c.lastMove = now
    }
    // a travelling job that keeps moving is making progress
    if (c.travelling && now - c.lastMove < 10000)
      c.lastProgress = Math.max(c.lastProgress, now - c.stallMs + 15000)
    if (now - c.lastProgress > c.stallMs) {
      log(
        `[watchdog] STALL ${c.name}: no progress for ${((now - c.lastProgress) / 1000) | 0}s at step "${c.stepLabel}" pos ${fmt(p)}`
      )
      c.lastProgress = now
    }
    if (c.travelling && now - c.lastMove > c.moveMs) {
      log(
        `[watchdog] STUCK ${c.name}: hasn't moved for ${((now - c.lastMove) / 1000) | 0}s at ${fmt(p)} (step "${c.stepLabel}")`
      )
      c.lastMove = now
      // self-heal: second STUCK on the same step -> interrupt just this attempt (tunnel/pathfinder give up, job moves on)
      // escalation when it keeps getting stuck at the same spot: unstick -> ask for help -> reconnect (fresh physics/world)
      const key = `${Math.floor(p.x)},${Math.floor(p.y)},${Math.floor(p.z)}`
      if (globalThis.stuckSpot?.key === key) globalThis.stuckSpot.n++
      else globalThis.stuckSpot = { key, n: 1 }
      const sn = globalThis.stuckSpot.n
      if (sn === 3) {
        try {
          globalThis.N?.say?.(
            `Stuck at ${key}. Can someone help clear a path? I will reconnect if I am still stuck.`,
            { force: true }
          )
        } catch {}
      }
      if (sn >= 4) {
        log(`[watchdog] RELOG ${c.name}: stuck at ${key} ${sn} times, reconnecting for fresh physics`)
        globalThis.stuckSpot = null
        try {
          bot.quit('stuck: relogging')
        } catch {}
        return
      }
      if (c.stuckStep === c.stepLabel) {
        log(`[watchdog] UNSTICK ${c.name}: interrupting "${c.stepLabel}"`)
        globalThis.abortTunnel = true
        try {
          bot.pathfinder.setGoal(null)
          bot.clearControlStates()
          bot.stopDigging?.()
        } catch {}
        setTimeout(() => {
          if (!c.aborted) globalThis.abortTunnel = false
        }, 2500)
        c.stuckStep = null
      } else c.stuckStep = c.stepLabel
    }
    if ((bot.health ?? 20) < 10) log(`[watchdog] LOWHP ${c.name}: health ${bot.health?.toFixed(1)} at ${fmt(p)}`)
    if (now - lastBeat > 30000) {
      lastBeat = now
      log(
        `[status] ${c.name} | ${c.stepLabel} | ok ${c.okN} fail ${c.failN} | ${c.okN ? ((now - c.started) / 1000 / c.okN).toFixed(0) + 's/ok' : 'no ok yet'} | pos ${fmt(p)} hp ${bot.health?.toFixed(0)} food ${bot.food}`
      )
    }
  }, 5000)
  const status = () =>
    cur
      ? {
          name: cur.name,
          step: cur.stepLabel,
          ok: cur.okN,
          fail: cur.failN,
          done: cur.done,
          aborted: cur.abortWhy,
          secs: ((Date.now() - cur.started) / 1000) | 0,
          reasons: cur.reasons,
          result: cur.result
        }
      : null
  globalThis.J = {
    loadedAt: Date.now(),
    run,
    runFile,
    clearResume,
    stop: () => {
      clearResume()
      cur?.abort('stopped by request', 'STOP')
    },
    status
  }
  // Resume only the job belonging to this load.
  clearTimeout(globalThis.__resumeTimer)
  try {
    const pend = JSON.parse(fs.readFileSync(RESUME, 'utf8'))
    if (pend && Date.now() - pend.at < 2 * 3600000) {
      globalThis.__resumeTimer = setTimeout(() => {
        globalThis.__resumeTimer = null
        if (bot._client.ended) return
        const st = globalThis.J?.status?.()
        if (st && !st.done) return
        log(`[job] resuming ${pend.file} after reconnect`)
        runFile(pend.file, pend.prelude).catch(() => {})
      }, 10000)
    }
  } catch {}
  return ['run', 'stop', 'status']
}
