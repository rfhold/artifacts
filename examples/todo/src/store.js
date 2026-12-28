import { mcp, notifications, standalone } from 'shell:bridge'
import { intents } from 'shell:intents'
import { allTasks, definition, due, reminderId } from './model'
import { parse } from './time.js'

/* Changes show at once and save in order, one task at a time. A failed save says so and reloads the task. */
export function createStore(storeId) {
  const rows = new Map(), subs = new Set(), recent = new Set(), gone = new Set(), life = new AbortController()
  const paired = standalone()
  let reminders = new Map(), reading, again = false, warned = false
  const call = async (name, args) => {
    const result = await mcp.server('todo').callTool({ name, arguments: args }, { signal: life.signal })
    if (result.isError) throw Error(result.content?.[0]?.text || 'That didn’t save')
    return result.structuredContent
  }
  const future = at => at > Date.now() ? at : null
  const s = {
    ready: false, focus: undefined, toast: () => {}, status: () => {},
    // Finished tasks stay visible until they are cleared or the app reopens.
    get tasks() { return [...rows.values()].filter(t => !t.done || recent.has(t.id)) },
    open: () => [...rows.values()].filter(t => !t.done),
    finished: () => [...rows.values()].filter(t => t.done),
    timed: () => s.open().filter(t => t.at).sort((a, b) => a.at - b.at),
    sorted: () => [...s.timed(), ...s.open().filter(t => !t.at)],
    get: id => rows.get(id),
    on(f) { subs.add(f); return () => subs.delete(f) },
    emit: () => subs.forEach(f => f()),
    add(text) {
      const { title, at, every } = parse(text)
      if (title) return insert({ title: title.slice(0, 200).trim(), at, every })
    },
    set(t, change, note) {
      const { title, at, every, done } = t
      if ('at' in change && every) note ??= 'It no longer repeats'
      apply(t, change)
      if (note) s.toast(note, () => apply(t, { title, at: future(at), every, done }))
    },
    drop(t) {
      gone.add(t.id)
      rows.delete(t.id)
      queue(t, () => call('delete_task', { id: t.id, expectedRevision: t.revision }).catch(error => { gone.delete(t.id); throw error }))
      s.toast('Deleted', () => insert({ title: t.title, at: future(t.at), every: t.every, done: t.done }))
      s.emit()
    },
    clear() {
      const hidden = [...recent]
      recent.clear()
      s.toast('Cleared', () => { hidden.forEach(id => recent.add(id)); s.emit() })
      s.emit()
    },
    close: () => life.abort(),
  }

  function insert({ title, at = null, every, done = false }) {
    const key = crypto.randomUUID()
    const t = { id: `task-${key}`, title, at, every, done, revision: '', work: Promise.resolve(), busy: 0 }
    rows.set(t.id, t)
    queue(t, async () => {
      take(t, await call('create_task', { title, idempotencyKey: key }))
      if (done) take(t, await call('complete_task', { id: t.id, expectedRevision: t.revision }))
      else if (at) await remind(t)
    })
    s.emit()
    return t
  }
  const take = (t, row) => { t.revision = row.revision }

  function apply(t, change) {
    if (gone.has(t.id)) return
    const { done, title, at } = t
    Object.assign(t, 'at' in change ? { every: undefined } : {}, change)
    if (t.done) { recent.add(t.id); t.at = null } else recent.delete(t.id)
    const args = () => ({ id: t.id, expectedRevision: t.revision })
    if (t.title !== title) queue(t, async () => take(t, await call('update_task', { ...args(), title: t.title })))
    if (t.done && !done) queue(t, async () => take(t, await call('complete_task', args())))
    if (!t.done && done) queue(t, async () => take(t, await call('update_task', { ...args(), reopen: true })))
    // Completing a task ends its reminder on the server.
    if (!t.done && (t.at !== at || t.at && t.title !== title)) queue(t, () => remind(t))
    s.emit()
  }

  function queue(t, save) {
    t.busy++
    t.work = t.work.then(save).catch(error => {
      if (!life.signal.aborted) s.toast(plain(error))
    }).finally(() => { if (!--t.busy) void refresh() })
  }

  async function remind(t) {
    if (t.done || t.at && !future(t.at)) return
    if (!paired) throw Error('Open Todo from its own address to set timers')
    const id = await reminderId(storeId, t.id)
    const write = prior => {
      if (t.at) return prior ? intents.update(definition(id, storeId, t), prior.revision) : intents.create(definition(id, storeId, t))
      return prior && ['active', 'paused'].includes(prior.status) ? intents.cancel(id, prior.revision) : prior
    }
    const prior = reminders.get(id)
    let saved
    try { saved = await write(prior) }
    catch (error) {
      // Another device, or finishing the task, moved this reminder on.
      reminders = byId(await intents.list())
      if (reminders.get(id)?.revision === prior?.revision) throw error
      saved = await write(reminders.get(id))
    }
    if (saved) reminders.set(id, saved)
    if (t.at && !warned && await notifications.permission() === 'denied') {
      warned = true
      s.toast('Timer set, but this browser blocks notifications')
    }
  }

  async function read() {
    do {
      again = false
      const [tasks, list] = await Promise.all([allTasks(call), paired ? intents.list() : []])
      // Something saved meanwhile, so this copy may be old.
      if (again) continue
      if (![...rows.values()].some(t => t.busy)) reminders = byId(list)
      const byTask = new Map(list.filter(r => r.definition.task?.storeId === storeId).map(r => [r.definition.task.id, r]))
      const here = new Set(tasks.map(t => t.id))
      for (const [id, t] of rows) if (!here.has(id) && !t.busy) rows.delete(id)
      for (const { id, revision, fields } of tasks) {
        let t = rows.get(id)
        if (t?.busy || gone.has(id)) continue
        if (!t) rows.set(id, t = { id, work: Promise.resolve(), busy: 0 })
        Object.assign(t, { revision, title: fields.title, done: fields.completed }, due(fields.completed ? undefined : byTask.get(id)))
        if (!t.done) recent.delete(id)
      }
    } while (again)
    s.ready = true
    s.status('')
    s.emit()
  }
  function refresh() {
    if (life.signal.aborted) return
    if (reading) { again = true; return }
    reading = read().catch(error => { if (!life.signal.aborted) s.status(plain(error)) }).finally(() => { reading = undefined })
  }

  async function follow() {
    let wait = 1000
    while (!life.signal.aborted) {
      let reason = ''
      try {
        await mcp.ready()
        const stream = mcp.server('artifacts').listen({
          notifications: { resourceSubscriptions: [`artifacts://stores/${storeId}/collections/todos`] },
        }, { signal: life.signal })
        // The first message confirms the subscription, so the read after it misses nothing.
        for await (const _ of stream) { wait = 1000; refresh() }
      } catch (error) { reason = plain(error) }
      if (life.signal.aborted) return
      s.status(s.ready ? 'Reconnecting' : reason || 'Connecting')
      await new Promise(done => setTimeout(done, wait))
      wait = Math.min(wait * 2, 30_000)
    }
  }
  const wake = () => { if (!document.hidden) refresh() }
  document.addEventListener('visibilitychange', wake)
  const poll = setInterval(wake, 30_000)
  life.signal.addEventListener('abort', () => { clearInterval(poll); document.removeEventListener('visibilitychange', wake) })
  s.start = () => {
    if (!storeId) return s.status('Todo needs a task store in its settings')
    s.status('Connecting')
    void follow()
  }
  return s
}

const byId = list => new Map(list.map(r => [r.id, r]))
const plain = error => String(error?.message ?? error).replace(/^Error: /, '')
