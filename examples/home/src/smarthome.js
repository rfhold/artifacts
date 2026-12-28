export const title = value => String(value ?? '').replaceAll(/[_-]/g, ' ').replace(/^\w/, s => s.toUpperCase())

export async function read(server, uri, signal) {
  const reply = await server.readResource({ uri }, { signal: AbortSignal.any([signal, AbortSignal.timeout(20000)]) })
  signal.throwIfAborted()
  const block = reply.contents?.find(block => block.uri === uri && (!block.mimeType || block.mimeType === 'application/json'))
  if (typeof block?.text !== 'string') throw Error('Missing resource')
  return JSON.parse(block.text)
}

/* Every exposed entity, following pages of the same catalog only. */
export async function inventory(server, signal) {
  const base = 'smarthome://entities', rows = new Map(), seen = new Set()
  let uri = base
  do {
    seen.add(uri)
    const data = await read(server, uri, signal)
    if (!Array.isArray(data.entities)) throw Error('Invalid inventory')
    for (const row of data.entities) {
      if (/^[a-z0-9_]+\.[a-z0-9_]+$/.test(row?.entity_id) && typeof row.state === 'string') rows.set(row.entity_id, row)
    }
    uri = data.next_uri
    if (uri && (!uri.startsWith(`${base}/page/`) || seen.has(uri) || seen.size > 11)) throw Error('Invalid inventory page')
  } while (uri)
  return [...rows.values()]
}

export async function history(server, id, hours, signal) {
  const end = Date.now(), start = end - hours * 36e5
  const [from, to] = [start, end].map(at => encodeURIComponent(new Date(at).toISOString()))
  const data = await read(server, `smarthome://history/${id}/${from}/${to}`, signal)
  if (!Array.isArray(data.history)) throw Error('History unavailable')
  const points = data.history.filter(entry => entry.entity_id === id).flatMap(entry => entry.states)
    .map(point => ({ state: point.state, at: Date.parse(point.last_changed) })).sort((a, b) => a.at - b.at)
  return { points, start, end }
}

const openable = ['door', 'garage_door', 'opening', 'window']
export function stateText(row, state = row.state) {
  const { domain = row.entity_id.split('.')[0], device_class: type, unit_of_measurement: unit } = row
  if (!state || state === 'unknown' || state === 'unavailable') return state === 'unavailable' ? 'Offline' : 'Unknown'
  if (Number.isFinite(Date.parse(state)) && /^\d{4}-\d\d-\d\dT/.test(state)) return ago(Date.parse(state))
  if (domain === 'binary_sensor' && ['on', 'off'].includes(state)) {
    if (openable.includes(type)) return state === 'on' ? 'Open' : 'Closed'
    return state === 'on' ? 'Detected' : 'Clear'
  }
  if (domain === 'update') return state === 'on' ? 'Update ready' : 'Up to date'
  if (unit && Number.isFinite(+state)) return `${Math.round(state * 10) / 10}${/^[%°]/.test(unit) ? '' : ' '}${unit}`
  return title(state)
}

export function ago(at, now = Date.now()) {
  const date = new Date(at), days = Math.round((new Date(now).setHours(0, 0, 0, 0) - new Date(at).setHours(0, 0, 0, 0)) / 864e5)
  const time = date.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
  if (!days) return time
  if (days === 1) return `Yesterday ${time}`
  if (days === -1) return `Tomorrow ${time}`
  return date.toLocaleDateString([], { month: 'short', day: 'numeric' })
}

const GROUPS = [
  ['Doors', r => openable.includes(r.device_class) || r.domain === 'lock' || /lock/.test(r.entity_id) && r.domain === 'sensor'],
  ['Printer', r => /x1c|bambu/.test(r.entity_id)],
  ['Vacuum', r => /roborock/.test(r.entity_id)],
  ['Heat and air', r => r.domain === 'climate' || r.domain === 'weather' || /^sensor\..*(temperature|humidity|co2)/.test(r.entity_id)],
  ['Speakers and screens', r => r.domain === 'media_player'],
  ['Motion', r => r.device_class === 'motion' || r.device_class === 'occupancy'],
  ['Lights and switches', r => ['light', 'switch', 'fan'].includes(r.domain)],
  ['System', r => !['scene', 'camera', 'todo', 'notify', 'person', 'zone', 'device_tracker'].includes(r.domain)],
]
/* Everything the house reports, in the first group that takes it. */
export function grouped(rows) {
  const left = new Set(rows.map(r => ({ ...r, domain: r.entity_id.split('.')[0] })))
  return GROUPS.map(([name, takes]) => {
    const mine = [...left].filter(takes)
    mine.forEach(r => left.delete(r))
    return { name, rows: mine.sort((a, b) => nameOf(a).localeCompare(nameOf(b), undefined, { numeric: true })) }
  }).filter(group => group.rows.length)
}
export const nameOf = row => row.friendly_name || title(row.entity_id.split('.')[1])
