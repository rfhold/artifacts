import { keep, kept, mcp } from 'shell:bridge'
import { readParts, splitParts } from 'shell:geometry'
import { navigation } from 'shell:navigation'
import { session } from 'shell:session'
import * as F from './faktory.js'

const GLB = 'model/gltf-binary'
const KEEP = 24
const RECENT = 15 * 60000

export function createStore() {
  const subs = new Set(), life = new AbortController(), shapes = new Map(), details = new Map()
  let reading, again = false, live, soon
  const server = () => mcp.server('faktory')
  const s = {
    ready: false, models: [], work: [], ...F.parseRoute(navigation.current()), steps: [], requests: [], scroll: 0, session: null,
    toast: () => {}, status: () => {},
    on(f) { subs.add(f); return () => subs.delete(f) },
    emit: () => [...subs].forEach(f => subs.has(f) && f()),
    signal: life.signal,
    keep: top => { s.scroll = top },
    model: id => s.models.find(m => m.id === id),
    cover: F.cover,
    get busy() { return s.work.find(w => w.state === 'building') ?? s.work.find(w => w.draft && Date.now() - Date.parse(w.updated_at) < RECENT) },
    workOn: id => s.work.find(w => w.model_id === id),
    /* Saved models, then the ones that exist only as work. */
    get shelf() { return [...s.models, ...s.work.filter(w => !s.model(w.model_id)).map(w => ({ id: w.model_id, name: w.name ?? F.label(w.model_id) }))] },
    /* Opening a model or the shelf adds a step to go back to. Another view or version of the same model does not. */
    go(next) {
      const to = { id: s.id, version: s.version, view: s.view, ...next }, same = to.id === s.id
      navigation[same ? 'replace' : 'push'](F.routeOf(to))
      if (F.routeOf(to) !== F.routeOf(s)) move(to)
    },
    open(id) { s.go({ id, version: null, view: !s.model(id)?.current_successful_source_revision || s.workOn(id)?.state === 'building' ? 'Bench' : 'Parts' }) },
    home: () => s.go({ id: null, version: null, view: 'Parts' }),
    /* The outputs, pages and links of one model or version. */
    async outline(id, version) {
      const model = s.model(id), key = `${id} ${version ?? model?.current_successful_source_revision}`
      if (!details.has(key)) {
        const load = version ? F.json(server(), F.releaseUri(id, version), life.signal).then(r => F.releaseOutline(model?.name ?? F.label(id), r))
          : F.json(server(), F.detailUri(id), life.signal).then(F.currentOutline)
        details.set(key, load)
        load.catch(() => details.delete(key))
      }
      return details.get(key)
    },
    nameOf: id => s.model(id)?.name ?? s.workOn(id)?.name ?? F.label(id ?? ''),
    /* The chosen version, else the last good build, else the last good step of an unsaved model. */
    async latest(id) {
      const version = id === s.id ? s.version : null
      if (version || s.model(id)?.current_successful_source_revision) return s.outline(id, version)
      const steps = id === s.id && s.steps.length ? s.steps : F.stepsOf(await F.json(server(), F.workUri(id), life.signal))
      return { name: s.nameOf(id), pages: [], pdf: null, printSet: null, outputs: steps.findLast(step => step.outputs?.length)?.outputs ?? [] }
    },
    image: async uri => F.image(server(), uri, life.signal),
    releases: async id => (await F.json(server(), F.releasesUri(id), life.signal)).releases.map(r => r.release),
    /* One output as parts. Shapes never change behind their address, so keep the last few. */
    shape(output) {
      let found = shapes.get(output.uri)
      shapes.delete(output.uri)
      found ??= F.bytes(server(), output.uri, GLB, life.signal).then(data => readParts(data, { signal: life.signal, name: output.id }))
      shapes.set(output.uri, found)
      found.catch(() => shapes.delete(output.uri))
      if (shapes.size > KEEP) shapes.delete(shapes.keys().next().value)
      return found
    },
    /* The whole model. When its file is one lump, `better` gets the parts found by matching the other outputs. */
    async parts(outputs, better) {
      const whole = outputs.find(o => o.primary), parts = await s.shape(whole), other = F.pieces(outputs), key = `${whole.uri} split`
      if (Object.keys(parts).length > 1 || !other.length) return parts
      if (!shapes.has(key)) {
        const split = Promise.allSettled(other.map(o => s.shape(o))).then(list => splitParts(Object.values(parts)[0], list.flatMap(r => r.status === 'fulfilled' ? Object.values(r.value) : [])))
        shapes.set(key, split)
        if (better) { split.then(p => { if (Object.keys(p).length > 1) better(p) }).catch(() => {}); return parts }
      }
      return shapes.get(key)
    },
    bytes: (uri, type) => F.bytes(server(), uri, type, life.signal),
    print: async uri => F.printLink(await F.json(server(), uri, life.signal)),
    /* A linked session gets the request at once, with what is on screen. Without one it waits in Faktory. */
    async tell(text, about) {
      const { label = null, listening } = s.session.link
      await session.send({ text, about })
      s.toast(`${listening ? 'Sent to' : 'Waiting for'} ${label ?? 'your session'}`)
    },
    async ask(id, text, part) {
      const { request, requests } = await F.call(server(), 'request.create', { model_id: id, text, ...(part && { part }) }, life.signal)
      void refresh()
      return request ?? requests?.at(-1)
    },
    async unask(id, request) {
      await F.call(server(), 'request.delete', { model_id: id, request_id: request.id }, life.signal)
      void refresh()
    },
    start, close: () => life.abort(),
  }
  function move({ id, version, view }) {
    const other = id !== s.id
    if (other) { s.steps = []; s.requests = [] }
    Object.assign(s, { id, version, view })
    s.emit()
    if (other) void refresh()
  }

  async function load() {
    try {
      do {
        again = false
        await mcp.ready()
        if (!mcp.servers().includes('faktory')) throw Error('Unbound')
        const [{ models }, { work = [] }] = await Promise.all([F.json(server(), F.ROOT, life.signal), F.json(server(), 'faktory://work', life.signal).catch(() => ({}))])
        s.models = models.map(m => m.model).sort((a, b) => (b.updated_at?.seconds ?? 0) - (a.updated_at?.seconds ?? 0))
        s.work = work
        if (s.id && !s.model(s.id) && !s.workOn(s.id)) {
          Object.assign(s, { id: null, version: null, view: 'Parts' })
          navigation.replace('/')
        }
        const id = s.id
        if (id) {
          const [now, asked] = await Promise.allSettled([F.json(server(), F.workUri(id), life.signal), F.json(server(), F.requestsUri(id), life.signal)])
          if (id !== s.id) { again = true; continue }
          if (now.status === 'fulfilled') s.steps = F.stepsOf(now.value)
          if (asked.status === 'fulfilled') s.requests = asked.value.requests.filter(r => !r.done_at)
        }
      } while (again)
      s.ready = true
      keep({ models: s.models })
      s.status(s.busy?.state === 'building' ? `Building ${s.model(s.busy.model_id)?.name ?? F.label(s.busy.model_id)}` : '')
      s.emit()
      if (!live) void listen()
    } catch (error) {
      if (!life.signal.aborted) s.status(error.message === 'Unbound' ? 'Connect Faktory in Artifacts' : 'Can’t reach Faktory')
    }
  }
  /* The next open starts with the shelf as it was. */
  async function restore() {
    const last = await kept()
    if (s.ready || !last?.models?.length) return
    s.models = last.models
    s.ready = true
    s.emit()
  }
  function refresh() {
    if (life.signal.aborted || document.hidden) return
    if (reading) { again = true; return reading }
    return reading = load().finally(() => { reading = undefined })
  }

  /* Changes arrive as they happen. The regular refresh covers any gap. */
  async function listen() {
    const mine = live = new AbortController(), signal = AbortSignal.any([mine.signal, life.signal])
    let watchdog
    const alive = () => { clearTimeout(watchdog); watchdog = setTimeout(() => mine.abort(), 40000) }
    try {
      alive()
      for await (const { method, params } of server().streamEvents({ name: 'faktory.changed', arguments: {} }, { signal })) {
        alive()
        if (method === 'notifications/events/terminated') break
        const data = params?.data
        if (method === 'notifications/events/active' || params?.truncated || data) { clearTimeout(soon); soon = setTimeout(refresh, 80) }
      }
    } catch { /* The next refresh opens a new stream. */ }
    clearTimeout(watchdog)
    mine.abort()
    setTimeout(() => { if (live === mine) live = undefined }, 5000)
  }

  function start() {
    s.status('Connecting')
    const wake = () => {
      if (!document.hidden) return void refresh()
      live?.abort()
      live = undefined
    }
    document.addEventListener('visibilitychange', wake)
    const off = navigation.subscribe(next => {
      const to = F.parseRoute(next)
      if (F.routeOf(to) !== F.routeOf(s)) move(to)
    })
    let answered
    const unlink = session.subscribe(state => {
      s.session = state
      const done = state?.messages.filter(m => m.reply) ?? [], fresh = answered && done.findLast(m => !answered.has(m.id))
      if (state) answered = new Set(done.map(m => m.id))
      s.emit()
      if (fresh) s.toast(fresh.reply)
    })
    const poll = setInterval(refresh, 20000)
    life.signal.addEventListener('abort', () => { clearInterval(poll); clearTimeout(soon); off(); unlink(); document.removeEventListener('visibilitychange', wake) })
    restore().catch(() => {})
    void refresh()
  }
  return Object.assign(s, { refresh })
}
