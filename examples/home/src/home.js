const safety = ['door', 'garage_door', 'opening', 'window', 'lock', 'smoke', 'moisture', 'safety', 'gas']
const environment = ['temperature', 'humidity', 'carbon_dioxide', 'pm25', 'pressure', 'aqi', 'air_quality']
const presence = ['person', 'device_tracker', 'zone']
export const groups = {
  light: 'Lights', scene: 'Scenes', climate: 'Climate', fan: 'Fans', media_player: 'Media',
  switch: 'Switches', security: 'Entries & safety', environment: 'Air & comfort',
  motion: 'Motion', weather: 'Weather', presence: 'Occupancy',
  button: 'Buttons', sensor: 'Sensors', other: 'More',
}
export const title = value => String(value ?? '').replaceAll('_', ' ').replace(/^\w/, s => s.toUpperCase())
export const clock = value => Number.isFinite(new Date(value).getTime()) && value
  ? new Date(value).toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }) : 'Time unknown'

export function profile(config) {
  const display = config.mode === 'display'
  const resident = config.mode === 'resident'
  return {
    display, resident, controls: resident && config.controls === true,
    readOnlyDomains: Array.isArray(config.readOnlyDomains) ? config.readOnlyDomains : [],
    cameras: resident && config.cameras === true,
    presence: resident && config.presence === true,
    notifications: resident && config.notifications === true,
    tasks: resident && config.tasks === true,
    history: resident && config.history === true,
    temperatureUnit: config.temperatureUnit,
    roomLayout: Array.isArray(config.roomLayout) ? config.roomLayout : [],
  }
}

function groupFor({ domain, device_class: type }) {
  if (domain === 'lock' || domain === 'cover' || safety.includes(type)) return 'security'
  if (presence.includes(domain)) return 'presence'
  if (environment.includes(type)) return 'environment'
  if (['motion', 'occupancy', 'presence'].includes(type)) return 'motion'
  if (domain === 'binary_sensor') return 'sensor'
  return Object.hasOwn(groups, domain) ? domain : 'other'
}

export function project(catalog, devices, options) {
  if (!Array.isArray(catalog?.entities)) throw Error('Invalid inventory')
  const metadata = new Map()
  for (const group of devices?.devices ?? []) {
    for (const item of group.entities ?? []) metadata.set(item.entity_id, group)
  }
  const entries = new Map()
  for (const item of catalog.entities) {
    const id = item?.entity_id
    if (!/^[a-z0-9_]+\.[a-z0-9_]+$/.test(id) || typeof item.state !== 'string') continue
    const domain = id.split('.')[0]
    if (item.domain && item.domain !== domain) continue
    if (domain === 'camera' && !options.cameras || presence.includes(domain) && !options.presence) continue
    if (domain === 'todo' || !options.resident && ['automation', 'calendar', 'notify'].includes(domain)) continue
    const group = groupFor({ ...item, domain })
    if (options.display && !['environment', 'weather', 'light', 'climate', 'fan'].includes(group)) continue
    const meta = metadata.get(id)
    const name = item.friendly_name || meta?.name || title(id.split('.')[1])
    const room = item.area?.name ?? item.area ?? meta?.area?.name ?? meta?.area
    entries.set(id, {
      ...item, id, domain, name, group, room: typeof room === 'string' && room ? room : 'Unassigned',
      device: item.device_name || meta?.name, state_uri: item.state_uri === `smarthome://states/${id}` ? item.state_uri : null,
      camera_uri: domain === 'camera' && item.camera_uri === `smarthome://cameras/${id}` ? item.camera_uri : null,
    })
  }
  return [...entries.values()].sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }))
}

export function roomsOf(items, layout) {
  const areas = new Map()
  for (const item of items) {
    if (!areas.has(item.room)) areas.set(item.room, { name: item.room, items: [], floor: item.floor })
    areas.get(item.room).items.push(item)
  }
  const sorted = [...areas.values()].sort((a, b) => (a.floor ?? '').localeCompare(b.floor ?? '') || a.name.localeCompare(b.name))
  return sorted.map((area, index) => {
    const slot = layout[index] ?? {}
    return { ...area, order: Number.isInteger(slot.order) ? slot.order : index, wide: slot.wide === true, tall: slot.tall === true }
  }).sort((a, b) => a.order - b.order)
}

export function stateText(item) {
  const { domain, state, unit_of_measurement: unit, device_class: type } = item
  if (!state || state === 'unknown' || state === 'unavailable') return title(state || 'unknown')
  if (domain === 'scene' || domain === 'button') return `Last use · ${clock(state)}`
  if (domain === 'binary_sensor' && ['on', 'off'].includes(state)) {
    if (['door', 'garage_door', 'opening', 'window'].includes(type)) return state === 'on' ? 'Open' : 'Closed'
    return state === 'on' ? 'Detected' : 'Clear'
  }
  if (item.group === 'presence') return state === 'home' ? 'Home' : state === 'not_home' ? 'Away' : 'Unknown'
  return `${title(state)}${unit ? ` ${unit}` : ''}`
}

export function overview(items) {
  const by = group => items.filter(item => item.group === group)
  const entries = by('security')
  const light = by('light')
  const people = by('presence').filter(item => item.domain === 'person')
  const known = (list, positive, negative) => {
    const count = list.filter(item => positive.includes(item.state)).length
    const unknown = list.filter(item => ![...positive, ...negative].includes(item.state)).length
    return list.length ? `${count}${unknown ? ` · ${unknown} unknown` : ''}` : '—'
  }
  return [
    ['weather', 'Weather', by('weather')[0] && stateText(by('weather')[0])],
    ['light', 'Lights on', known(light, ['on'], ['off'])],
    ['security', 'Open or active', known(entries, ['open', 'on', 'unlocked'], ['closed', 'off', 'locked'])],
    ['climate', 'Climate', by('climate').map(stateText).join(' · ')],
    ['presence', 'At home', people.length && known(people, ['home'], ['not_home'])],
  ].filter(([group, , value]) => value && by(group).length)
}

export async function read(server, uri, signal) {
  const reply = await server.readResource({ uri }, { signal: AbortSignal.any([signal, AbortSignal.timeout(20000)]) })
  signal.throwIfAborted()
  const block = reply.contents?.find(block => block.uri === uri && (!block.mimeType || block.mimeType === 'application/json'))
  if (typeof block?.text !== 'string') throw Error('Missing resource')
  const data = JSON.parse(block.text)
  return data.result ?? data
}

export async function catalog(server, key, signal) {
  const base = `smarthome://${key}`
  const items = []
  const seen = new Set()
  let uri = base
  while (true) {
    seen.add(uri)
    const data = await read(server, uri, signal)
    if (!Array.isArray(data[key])) throw Error('Invalid catalog')
    items.push(...data[key])
    const next = data.next_uri
    const truncated = Boolean(data.truncated || data.next_cursor || next)
    if (typeof next !== 'string' || !next.startsWith(`${base}/page/`) || !/^[\w-]+$/.test(next.slice(base.length + 6)) ||
        seen.has(next) || seen.size >= 12) return { [key]: items, truncated }
    uri = next
  }
}

export function actionsOf(tools, name) {
  const schema = tools?.find(tool => tool.name === name)?.inputSchema
  return [...new Set([...(schema?.properties?.action?.enum ?? []),
    ...(schema?.oneOf ?? []).map(branch => branch.properties?.action?.const)].filter(action => typeof action === 'string'))]
}

export async function discover(server, options, signal) {
  const request = { signal: AbortSignal.any([signal, AbortSignal.timeout(15000)]) }
  const [resources, tools, events, templates] = await Promise.allSettled([
    server.listResources({}, request),
    options.controls || options.history || options.tasks ? server.listTools({}, request) : null,
    server.listEvents({}, request),
    options.history ? server.listResourceTemplates({}, request) : null,
  ])
  signal.throwIfAborted()
  const listed = key => resources.value?.resources?.some(item => item.uri === `smarthome://${key}`)
  const stream = events.value?.events?.find(event => event.name === 'entity.state.changed')
  const targets = listed('capabilities') || stream?.inputSchema?.properties?.entity_ids ||
    stream?.inputSchema?.required?.includes('entity_ids')
  const historyUri = templates.value?.resourceTemplates?.some(resource =>
    resource.uriTemplate === 'smarthome://history/{entity_id}/{start}/{end}')
  const direct = options.controls ? (tools.value?.tools ?? [])
    .map(tool => tool.name)
    .filter(name => /^(light|switch|scene|climate|media_player|fan)_/.test(name))
    .map(name => name.replace(/^(media_player|[^_]+)_/, '$1.')) : []
  const tasks = options.tasks && listed('todo')
  return {
    entities: !listed('capabilities') || listed('entities'),
    devices: listed('devices') ?? true,
    scoped: listed('capabilities'),
    presence: options.presence && listed('presence'),
    notifications: options.notifications && listed('notifications'),
    tasks,
    taskTools: tasks ? (tools.value?.tools ?? []).map(tool => tool.name)
      .filter(name => ['todo_add_item', 'todo_complete_item'].includes(name)) : [],
    direct,
    actions: options.controls ? [...new Set([...direct, ...actionsOf(tools.value?.tools, 'execute')])] : [],
    history: options.history && (historyUri ? 'resource' : actionsOf(tools.value?.tools, 'query').includes('history.get') && 'query'),
    stream: stream && (targets ? 'targets' : !stream.inputSchema?.required?.length && 'all'),
  }
}

export function streamRecovery(setStale) {
  let generation = 0
  return {
    interrupt() { generation++; setStale(true) },
    begin() {
      const start = generation
      return () => { if (generation === start) setStale(false) }
    },
  }
}

export function stateSubscription(items, mode) {
  const ids = [...new Set(items.filter(item => item.group !== 'presence' &&
    !['camera', 'todo', 'notify'].includes(item.domain)).map(item => item.id))].sort().slice(0, 256)
  if (!mode || !ids.length) return null
  return { name: 'entity.state.changed', arguments: mode === 'targets' ? { entity_ids: ids } : {} }
}

export async function snapshot(server, options, capabilities, signal) {
  const [entities, devices, occupancy, inbox] = await Promise.all([
    capabilities.entities === false ? { entities: [] } : catalog(server, 'entities', signal),
    capabilities.devices && !capabilities.scoped ? catalog(server, 'devices', signal).catch(() => null) : null,
    capabilities.presence ? read(server, 'smarthome://presence', signal).catch(() => null) : null,
    capabilities.notifications ? read(server, 'smarthome://notifications', signal).catch(() => null) : null,
  ])
  signal.throwIfAborted()
  for (const person of occupancy?.people ?? []) {
    const state = person.status === 'in_zone' && person.zone_id === 'zone.home' ? 'home' :
      person.status === 'away' ? 'not_home' : 'unknown'
    entities.entities.push({ entity_id: person.entity_id, state, last_updated: person.last_updated })
  }
  return {
    items: project(entities, devices, options), at: Date.now(), partial: entities.truncated,
    roomsPartial: !capabilities.scoped && (!devices || devices.truncated),
    messages: inbox?.notifications?.slice(-64).reverse(),
    privateGap: capabilities.presence && !occupancy || capabilities.notifications && !inbox,
  }
}

export async function camera(server, entity, signal) {
  const uri = entity.camera_uri
  if (!uri || uri !== `smarthome://cameras/${entity.id}` || entity.domain !== 'camera') throw Error('No camera')
  const reply = await server.readResource({ uri }, { signal: AbortSignal.any([signal, AbortSignal.timeout(20000)]) })
  signal.throwIfAborted()
  const block = reply.contents?.find(value => value.uri === uri)
  if (!['image/jpeg', 'image/png', 'image/webp'].includes(block?.mimeType) ||
      typeof block.blob !== 'string' || block.blob.length > 5592408 || !/^[A-Za-z0-9+/]+={0,2}$/.test(block.blob)) {
    throw Error('Invalid snapshot')
  }
  return `data:${block.mimeType};base64,${block.blob}`
}

export async function history(server, items, hours, signal, mode = 'query') {
  const end = Date.now()
  const limit = mode === 'resource' ? 1 : 10
  const input = {
    entity_ids: items.slice(0, limit).map(item => item.id),
    start: new Date(end - hours * 3600000).toISOString(), end: new Date(end).toISOString(),
  }
  const result = mode === 'resource'
    ? { structuredContent: await read(server, `smarthome://history/${input.entity_ids[0]}/${encodeURIComponent(input.start)}/${encodeURIComponent(input.end)}`, signal) }
    : await server.callTool({ name: 'query', arguments: { action: 'history.get', input } },
      { signal: AbortSignal.any([signal, AbortSignal.timeout(20000)]) })
  signal.throwIfAborted()
  const data = result.structuredContent
  if (result.isError || !Array.isArray(data?.history)) throw Error('History unavailable')
  const points = data.history.flatMap(entry => {
    if (!input.entity_ids.includes(entry.entity_id)) return []
    return entry.states.map(point => ({ id: entry.entity_id, state: point.state, at: point.last_changed }))
  })
  return { points, partial: Boolean(data.truncated || data.gaps?.length || items.length > limit) }
}
