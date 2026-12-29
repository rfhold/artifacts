import { keep, kept, mcp, recall, remember } from 'shell:bridge'
import { clamp } from 'shell:dots'
import { ago, inventory, nameOf } from './smarthome.js'

export const WARM = '#ffe0b0'
// Lamps report every step of a fade, so ignore reports right after a command.
const HOLD = 4000
// A plugged-in charger draws a few watts while it waits for the car.
const CHARGING = 100
/* The drawing knows these places. Settings name the device behind each one: { house: { table: 'light.…' } }. */
const ROOMS = [
  { id: 'bed', name: 'Bedroom', lamps: ['ceil', 'doorn', 'winn'] },
  { id: 'hall', name: 'Hall', lamps: ['tree'] },
  { id: 'lab', name: 'Lab', lamps: ['x1c'] },
  { id: 'entry', name: 'Entry', lamps: ['table'] },
  { id: 'living', name: 'Living room', brief: 'Living', lamps: ['f1', 'f2', 'f3', 'couch'] },
  { id: 'kitchen', name: 'Kitchen', lamps: ['kn', 'ks'] },
  { id: 'garage', name: 'Garage', lamps: [] },
  { id: 'yard', name: 'Yard', lamps: ['out'] },
]

export function createStore(config) {
  const house = config.house ?? {}
  const subs = new Set(), rows = new Map(), lanes = new Map(), learned = new Map(), life = new AbortController()
  let reading, again = false, live, settling, touched = 0, at
  const lamp = id => ({ id, entity: house[id], name: '', level: 0, shown: 0, last: 70, color: WARM, known: false, gone: false, can: false, dim: false })
  const rooms = ROOMS.map(({ lamps, ...room }) => ({ ...room, lights: lamps.filter(id => house[id]).map(lamp) }))
  const s = {
    // While `old` is set, the page shows how the house was then and changes nothing.
    ready: false, old: 0, rooms, lights: rooms.flatMap(r => r.lights),
    zones: [['up', 'Upstairs'], ['down', 'Downstairs']].filter(([id]) => house[id]).map(([id, name]) => ({ id, name, entity: house[id], now: null, to: 70, lo: 60, hi: 80, step: 1, off: false, can: false })),
    locks: [['front', 'Front door'], ['back', 'Back door']].filter(([id]) => house[id]).map(([id, name]) => ({ id, name, entity: house[id], shut: true, state: '', can: false })),
    charger: { entity: house.charger, on: false, can: false, watts: null, charging: false },
    scenes: [], scene: null, doors: [], closet: false, weather: '',
    toast: () => {}, status: () => {},
    rows: () => [...rows.values()],
    row: id => rows.get(id),
    on(f) { subs.add(f); return () => subs.delete(f) },
    emit: () => subs.forEach(f => f()),
    level(l, v, restore) {
      if (l.gone || !l.can) return
      v = l.dim ? clamp(Math.round(v), 0, 100) : v >= 50 ? 100 : 0
      if (v === l.level) return
      l.level = v
      if (v) l.last = v
      s.scene = null
      touched = Date.now()
      send(l.entity, [v ? ['light_turn_on', l.dim && !restore ? { brightness_pct: v } : {}] : ['light_turn_off']])
    },
    toggle(list) {
      const any = list.some(l => l.level), was = list.filter(l => l.was)
      if (any) for (const l of list) { l.was = !!l.level; s.level(l, 0) }
      // A lamp this page has not seen lit returns to its own last level.
      else for (const l of was.length ? was : list) s.level(l, l.dim ? l.last : 100, !l.seen)
      s.emit()
    },
    play(scene) {
      s.scene = scene
      for (const l of s.lights) release(l.entity)
      send(scene.entity, [['scene_activate']])
      s.emit()
    },
    heat(z, to) {
      if (!z.can) return
      z.to = clamp(Math.round(to / z.step) * z.step, z.lo, z.hi)
      send(z.entity, [...(z.off ? [['climate_turn_on']] : []), ['climate_set_temperature', { temperature: z.to }]], 500)
      s.emit()
    },
    lock(d, shut) {
      if (s.old) return s.toast('Still connecting')
      if (!d.can) return s.toast('This app can show the locks but not turn them')
      d.state = shut ? 'locking' : 'unlocking'
      send(d.entity, [[shut ? 'lock_lock' : 'lock_unlock']])
      s.emit()
    },
    charge() {
      const c = s.charger
      if (!c.can) return
      c.on = !c.on
      c.charging = false
      send(c.entity, [[c.on ? 'switch_turn_on' : 'switch_turn_off']])
      s.emit()
    },
    /* Any other allowed action, from the list of everything. */
    act(id, action, args) { send(id, [[action.replace('.', '_'), args]]) },
    tick(now) {
      if (now === at) return
      const k = 1 - Math.exp(-Math.min(60, now - (at ?? now)) / 110)
      at = now
      for (const l of s.lights) { l.shown += (l.level - l.shown) * k; if (Math.abs(l.level - l.shown) < .4) l.shown = l.level }
    },
    server: () => mcp.server('home'),
    signal: life.signal,
    start, close: () => life.abort(),
  }

  /* One call at a time per device. A newer value replaces a waiting one. */
  function send(id, calls, delay = 0) {
    if (!lanes.has(id)) lanes.set(id, {})
    const lane = lanes.get(id)
    lane.next = calls
    lane.until = Infinity
    clearTimeout(lane.timer)
    if (delay) lane.timer = setTimeout(() => run(id, lane), delay)
    else run(id, lane)
  }
  async function run(id, lane) {
    if (lane.busy) return
    lane.busy = true
    while (lane.next && !life.signal.aborted) {
      const calls = lane.next
      lane.next = undefined
      try {
        for (const [name, args] of calls) {
          const result = await mcp.server('home').callTool({ name, arguments: { entity_id: id, ...args } },
            { signal: AbortSignal.any([life.signal, AbortSignal.timeout(22000)]) })
          if (result.isError) throw Error(result.content?.[0]?.text)
        }
        lane.until = Date.now() + HOLD
      } catch {
        if (life.signal.aborted) return
        if (!lane.next) lane.until = 0
        s.toast(`${rows.has(id) ? nameOf(rows.get(id)) : 'That'} didn’t respond`)
      }
    }
    lane.busy = false
    if (lane.until === Infinity) return
    clearTimeout(settling)
    settling = setTimeout(refresh, lane.until ? HOLD + 100 : 0)
  }
  const held = id => lanes.has(id) && (lanes.get(id).busy || Date.now() < lanes.get(id).until)
  function release(id) { const lane = lanes.get(id); if (lane && !lane.busy && !lane.next) lane.until = 0 }

  function apply(id) {
    const row = rows.get(id), { state, actions = {}, values = {} } = row
    const l = s.lights.find(v => v.entity === id)
    if (l) {
      l.name = nameOf(row)
      l.known = true
      l.gone = state === 'unavailable'
      l.can = 'light.turn_on' in actions
      l.dim = actions['light.turn_on']?.field === 'brightness_pct'
      if (held(id)) return
      l.level = state !== 'on' ? 0 : Number.isFinite(values.brightness) ? Math.max(1, Math.round(values.brightness / 2.55)) : 100
      if (l.level) { l.last = l.level; l.seen = true }
      return
    }
    const z = s.zones.find(v => v.entity === id)
    if (z) {
      const spec = actions['climate.set_temperature'], celsius = spec?.max < 50
      z.can = !!spec
      if (spec) Object.assign(z, { step: celsius ? .5 : 1, lo: Math.max(spec.min, celsius ? 15 : 60), hi: Math.min(spec.max, celsius ? 27 : 80) })
      z.now = values.current_temperature ?? null
      if (held(id)) return
      z.off = state === 'off' || state === 'unavailable'
      if (Number.isFinite(values.temperature)) z.to = values.temperature
      return
    }
    const d = s.locks.find(v => v.entity === id)
    if (d) return void Object.assign(d, { state, shut: ['locked', 'unlocking'].includes(state), can: 'lock.lock' in actions && 'lock.unlock' in actions })
    if (id === s.charger.entity) {
      s.charger.can = 'switch.turn_on' in actions
      if (!held(id)) s.charger.on = state === 'on'
    }
  }

  /* What follows from the whole house. */
  function derive() {
    s.weather = rows.get(house.weather)?.state ?? ''
    s.doors = s.rows().filter(r => ['door', 'garage_door'].includes(r.device_class))
    s.closet = rows.get(house.closet)?.state === 'on'
    const power = rows.get(house.power), draw = power ? parseFloat(power.state) * (power.unit_of_measurement === 'kW' ? 1000 : 1) : NaN
    s.charger.watts = Number.isFinite(draw) ? draw : null
    s.charger.charging = s.charger.on && draw > CHARGING
    const all = s.rows().filter(r => r.entity_id.startsWith('scene.') && 'scene.activate' in (r.actions ?? {}))
    const when = r => Date.parse(r?.state) || 0
    if (s.scenes.length !== all.length) {
      s.scenes = all.sort((a, b) => when(b) - when(a)).map(r => s.scenes.find(v => v.id === r.entity_id) ?? { id: r.entity_id, entity: r.entity_id, name: nameOf(r), set: learned.get(r.entity_id) })
    }
    // The last scene holds until somebody changes a lamp.
    const last = s.scenes.reduce((a, b) => when(rows.get(b.entity)) > when(rows.get(a?.entity)) ? b : a, null)
    const changed = Math.max(0, ...s.lights.filter(l => l.known && !l.gone && l.id !== 'x1c').map(l => Date.parse(rows.get(l.entity).last_updated) || 0))
    if (!lanes.get(s.scene?.entity)?.busy) s.scene = last && when(rows.get(last.entity)) > Math.max(touched, changed - 15000) ? last : null
  }

  // Home Assistant does not say what a scene sets, so its picture is how the house looked with it on.
  function learn() {
    const scene = s.scene
    if (!scene || s.lights.some(l => held(l.entity)) || Date.now() - Date.parse(rows.get(scene.entity).state) < 5000) return
    const set = Object.fromEntries(s.lights.filter(l => l.level && l.id !== 'x1c').map(l => [l.id, l.level]))
    if (JSON.stringify(set) === JSON.stringify(scene.set)) return
    scene.set = set
    learned.set(scene.entity, set)
    remember('scenes', JSON.stringify(Object.fromEntries(learned)))
  }

  async function load() {
    try {
      do {
        again = false
        await mcp.ready()
        if (!mcp.servers().includes('home')) throw Error('Unbound')
        const list = await inventory(mcp.server('home'), life.signal)
        const here = new Set(list.map(r => r.entity_id))
        for (const id of rows.keys()) if (!here.has(id)) rows.delete(id)
        for (const row of list) { rows.set(row.entity_id, row); apply(row.entity_id) }
        derive()
        learn()
      } while (again)
      s.ready = true
      s.old = 0
      keep({ at: Date.now(), rows: s.rows().map(({ actions, ...row }) => row) })
      s.status(s.lights.length ? '' : 'Home needs its devices in its settings')
      s.emit()
      if (!live) void follow()
    } catch (error) {
      if (!life.signal.aborted) s.status(error.message === 'Unbound' ? 'Connect SmartHome in Artifacts' : `Can’t reach the house${s.old ? `, as of ${ago(s.old)}` : ''}`)
    }
  }
  /* The next open starts with the house as it was. Without actions, none of it can be switched. */
  async function restore() {
    const last = await kept()
    if (s.ready || !Array.isArray(last?.rows) || !(Date.now() - last.at < 864e5)) return
    for (const row of last.rows) { rows.set(row.entity_id, { ...row, actions: {} }); apply(row.entity_id) }
    derive()
    s.ready = true
    s.old = last.at
    s.status(`As of ${ago(last.at)}, connecting`)
    s.emit()
  }
  function refresh() {
    if (life.signal.aborted || document.hidden) return
    if (reading) { again = true; return reading }
    return reading = load().finally(() => { reading = undefined })
  }

  /* Changes arrive as they happen. The regular refresh covers any gap. */
  async function follow() {
    const mine = live = new AbortController()
    const signal = AbortSignal.any([mine.signal, life.signal])
    let watchdog
    const alive = () => { clearTimeout(watchdog); watchdog = setTimeout(() => mine.abort(), 40000) }
    try {
      alive()
      const events = mcp.server('home').streamEvents({ name: 'entity.state.changed', arguments: { entity_ids: [...rows.keys()].filter(id => !/^(camera|todo|notify|person|zone|device_tracker)\./.test(id)).sort() } }, { signal })
      for await (const { method, params } of events) {
        alive()
        if (method === 'notifications/events/terminated') break
        if (method === 'notifications/events/active' || params?.truncated) void refresh()
        const data = params?.data, row = rows.get(data?.entity_id)
        if (!row || typeof data.state !== 'string') continue
        const { entity_id: id, state, values, availability, observed_at: last_updated } = data
        rows.set(id, { ...row, state, values, availability, last_updated, ...(state !== row.state && { last_changed: last_updated }) })
        apply(id)
        derive()
        s.emit()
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
    const poll = setInterval(refresh, 30000)
    life.signal.addEventListener('abort', () => { clearInterval(poll); clearTimeout(settling); document.removeEventListener('visibilitychange', wake) })
    restore().catch(() => {})
    recall('scenes').then(saved => {
      for (const [id, set] of Object.entries(JSON.parse(saved ?? '{}'))) if (!learned.has(id)) learned.set(id, set)
      for (const scene of s.scenes) scene.set ??= learned.get(scene.entity)
    }).catch(() => {})
    void refresh()
  }
  return s
}
