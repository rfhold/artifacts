import { read } from './home.js'

const power = [
  ['turn_on', 'Turn on', 'on'],
  ['turn_off', 'Turn off', 'off'],
]
const operations = {
  light: [...power, ['turn_on', 'Brightness', null, 'brightness_pct']],
  scene: [['activate', 'Activate scene']],
  switch: power,
  fan: [...power, ['set_percentage', 'Speed', null, 'percentage']],
  climate: [...power, ['set_temperature', 'Set temperature', null, 'temperature']],
  media_player: [...power, ['play', 'Play', 'playing'], ['pause', 'Pause', 'paused'], ['stop', 'Stop', 'idle'],
    ['volume_set', 'Volume', null, 'volume_level']],
}

function bounds(item, field, options) {
  if (field === 'temperature') {
    const unit = item.temperature_unit ?? item.unit_of_measurement ?? options.temperatureUnit
    if (['°F', 'F'].includes(unit)) return [55, 85, 1, '°F']
    if (['°C', 'C'].includes(unit)) return [13, 29, 0.5, '°C']
    return null
  }
  return field === 'volume_level' ? [0, 1, 0.01, '%'] : [1, 100, 1, '%']
}

export function controls(item, actions, options) {
  if (options.readOnlyDomains?.includes(item.domain)) return []
  if (!options.controls || !item.state_uri || item.available === false || item.state === 'unavailable' ||
    item.availability && item.availability !== 'available' ||
    (item.state === 'unknown' && item.domain !== 'scene') || !Object.hasOwn(operations, item.domain)) return []
  const capabilities = item.capabilities
  const advertised = capabilities?.actions ?? item.supported_actions
  const result = []
  for (const [verb, label, expected, field] of operations[item.domain]) {
    const action = `${item.domain}.${verb}`
    const spec = item.actions?.[action]
    if (!actions.includes(action) || item.actions && (!spec || field && spec.field !== field) ||
      advertised && !advertised.some(entry => (entry.action ?? entry) === action)) continue
    const control = { action, label, field, expected }
    if (field) {
      const range = bounds(item, field, options)
      if (!range) continue
      const limit = spec ?? capabilities?.fields?.[field]
      if (limit === false || limit?.writable === false) continue
      const [lower, upper, increment, unit] = range
      const step = Number(limit?.step ?? increment)
      const floor = Number(limit?.min ?? lower)
      const min = floor + Math.max(0, Math.ceil((lower - floor) / step)) * step
      const max = Math.min(upper, limit?.max ?? upper)
      if (![min, max, step].every(Number.isFinite) || step <= 0 || min > max) continue
      const current = observedLevel(item, field) ?? limit?.value
      const initial = field === 'volume_level' ? 0.15 : field === 'temperature' ? (min + max) / 2 : 50
      const start = Number.isFinite(current) ? current : initial
      const value = min + step * Math.max(0, Math.min(Math.floor((max - min) / step), Math.round((start - min) / step)))
      Object.assign(control, { min, max, step, unit, current, value: Number(value.toPrecision(14)) })
    }
    result.push(control)
  }
  return result
}

export function displayValue(control, value) {
  return `${control.field === 'volume_level' ? Math.round(value * 100) : control.field === 'percentage' ? Math.round(value) : value}${control.unit}`
}

function observedLevel(item, field) {
  if (field === 'brightness_pct' && Number.isFinite(item.values?.brightness)) return Math.round(item.values.brightness / 2.55)
  return item.values?.[field] ?? item[field]
}

export function command(item, control, value) {
  const input = { entity_id: item.id }
  if (control.field) {
    const steps = (value - control.min) / control.step
    if (!Number.isFinite(value) || value < control.min || value > control.max ||
        Math.abs(Math.round(steps) - steps) > 1e-6) throw Error('Invalid value')
    input[control.field] = control.field === 'percentage' ? Math.round(value) : value
  }
  return { action: control.action, input }
}

async function exact(server, item, signal) {
  if (item.state_uri !== `smarthome://states/${item.id}`) throw Error('Invalid state link')
  const response = await read(server, item.state_uri, signal)
  const state = response.entities?.[0] ?? response
  if (state.entity_id !== item.id || !state.entity_id.startsWith(`${item.domain}.`) ||
      typeof state.state !== 'string') throw Error('Target changed')
  return { ...item, ...state, id: item.id, domain: item.domain, state_uri: item.state_uri }
}

export async function send(server, item, review, actions, options, signal, progress) {
  let dispatched = false
  try {
    const before = await exact(server, item, signal)
    if (before.state !== item.state || before.last_updated !== item.last_updated) return 'changed'
    const control = controls(before, actions, options).find(choice =>
      choice.action === review.action && choice.field === review.field && choice.unit === review.unit)
    if (!control) return 'changed'
    const payload = command(before, control, review.value)
    signal.throwIfAborted()
    dispatched = true
    progress('sent')
    const call = options.direct?.includes(control.action)
      ? { name: control.action.replace('.', '_'), arguments: payload.input }
      : { name: 'execute', arguments: payload }
    const result = await server.callTool(call,
      { signal: AbortSignal.any([signal, AbortSignal.timeout(22000)]) })
    const ack = result.structuredContent
    if (result.isError || !(ack?.success === true || ack?.acknowledged === true) ||
        ack.action !== control.action || ack.entity_id !== item.id) return 'unknown'
    progress('observe')
    const observed = await exact(server, item, signal)
    if (control.field) {
      return observedLevel(observed, control.field) === payload.input[control.field] ? 'observed' : 'unverified'
    }
    return control.expected && observed.state === control.expected ? 'observed' : 'unverified'
  } catch {
    return dispatched ? 'unknown' : 'changed'
  }
}
