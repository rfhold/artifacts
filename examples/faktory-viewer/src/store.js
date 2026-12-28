import { mcp } from 'shell:bridge'
import { readParts, splitParts } from 'shell:geometry'
import { navigation } from 'shell:navigation'
import * as F from './faktory.js'

const GLB = 'model/gltf-binary'
const KEEP = 24
const RECENT = 15 * 60000

export function createStore() {
  const subs = new Set(), life = new AbortController(), shapes = new Map(), details = new Map()
  let reading, again = false, live, soon
  const server = () => mcp.server('faktory')
  const route = F.parseRoute(navigation.current())
  const s = {
    ready: false, models: [], work: [], id: route.id, version: route.version, steps: [], requests: [], bench: null,
    toast: () => {}, status: () => {},
    on(f) { subs.add(f); return () => subs.delete(f) },
    emit: () => [...subs].forEach(f => f()),
    signal: life.signal,
    model: id => s.models.find(m => m.id === id),
    cover: F.cover,
    get busy() { return s.work.find(w => w.state === 'building') ?? s.work.find(w => w.draft && Date.now() - Date.parse(w.updated_at) < RECENT) },
    choose(id, version = null) {
      s.id = id
      s.version = version
      if (id) follow(id)
      navigation.replace(id ? `/models/${encodeURIComponent(id)}${version ? `/releases/${version}` : ''}` : '/')
      s.emit()
      void refresh()
    },
    look(id) { if (s.model(id)) s.choose(id); else { s.id = s.version = null; follow(id); s.emit(); void refresh() } },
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
    /* The model Section and Sheets look at. */
    get focus() { return s.id ?? s.bench ?? s.models[0]?.id ?? null },
    nameOf: id => s.model(id)?.name ?? s.work.find(w => w.model_id === id)?.name ?? F.label(id ?? ''),
    /* The chosen version, else the last good build, else the last good step of an unsaved model. */
    async latest(id) {
      const version = id === s.id ? s.version : null
      if (version || s.model(id)?.current_successful_source_revision) return s.outline(id, version)
      const steps = id === s.bench ? s.steps : F.stepsOf(await F.json(server(), F.workUri(id), life.signal))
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
  const follow = id => { if (s.bench !== id) { s.bench = id; s.steps = []; s.requests = [] } }

  async function load() {
    try {
      do {
        again = false
        await mcp.ready()
        if (!mcp.servers().includes('faktory')) throw Error('Unbound')
        const [{ models }, { work = [] }] = await Promise.all([F.json(server(), F.ROOT, life.signal), F.json(server(), 'faktory://work', life.signal).catch(() => ({}))])
        s.models = models.map(m => m.model).sort((a, b) => (b.updated_at?.seconds ?? 0) - (a.updated_at?.seconds ?? 0))
        s.work = work
        if (s.id && !s.model(s.id)) { s.id = null; s.version = null }
        // A model that was never saved exists only as work.
        if (!s.model(s.bench) && !work.some(w => w.model_id === s.bench)) s.bench = null
        if (!s.bench) follow(s.id ?? s.busy?.model_id ?? work[0]?.model_id ?? null)
        const id = s.bench
        if (id) {
          const [now, asked] = await Promise.allSettled([F.json(server(), F.workUri(id), life.signal), F.json(server(), F.requestsUri(id), life.signal)])
          if (id !== s.bench) { again = true; continue }
          if (now.status === 'fulfilled') s.steps = F.stepsOf(now.value)
          if (asked.status === 'fulfilled') s.requests = asked.value.requests.filter(r => !r.done_at)
        }
      } while (again)
      s.ready = true
      s.status(s.busy?.state === 'building' ? `Building ${s.model(s.busy.model_id)?.name ?? F.label(s.busy.model_id)}` : '')
      s.emit()
      if (!live) void listen()
    } catch (error) {
      if (!life.signal.aborted) s.status(error.message === 'Unbound' ? 'Connect Faktory in Artifacts' : 'Can’t reach Faktory')
    }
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
        if (data?.kind === 'work' && data.state === 'building') follow(data.model_id)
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
      const { id, version } = F.parseRoute(next)
      if (id !== s.id || version !== s.version) { s.id = id; s.version = version; if (id) follow(id); s.emit() }
    })
    const poll = setInterval(refresh, 20000)
    life.signal.addEventListener('abort', () => { clearInterval(poll); clearTimeout(soon); off(); document.removeEventListener('visibilitychange', wake) })
    void refresh()
  }
  return Object.assign(s, { sheets: route.sheets, refresh })
}
