import test from 'node:test'
import assert from 'node:assert/strict'
import { actionsOf, camera, catalog, discover, history, overview, profile, project, roomsOf, snapshot } from './src/home.js'
import { command, controls, send } from './src/controls.js'

const resident = profile({ mode: 'resident', controls: true, temperatureUnit: '°C' })
const signal = new AbortController().signal
const row = (id, state = 'off') => ({ entity_id: id, state, state_uri: `smarthome://states/${id}`, last_updated: '2026-01-01T00:00:00Z' })
const response = (uri, value) => ({ contents: [{ uri, mimeType: 'application/json', text: JSON.stringify(value) }] })
const light = row('light.desk')
const entity = project({ entities: [light] }, null, resident)[0]
const actions = ['light.turn_on', 'light.turn_off', 'lock.unlock', 'home_assistant.restart']
const level = controls(entity, actions, resident).find(choice => choice.field)

test('legacy raw catalog, tool discovery and room metadata', async () => {
  const server = {
    listTools: async () => ({ tools: [{ name: 'execute', inputSchema: { properties: { action: { enum: actions } } } }] }),
    listEvents: async () => { throw Error('Unsupported') },
    listResources: async () => ({ resources: [{ uri: 'smarthome://devices' }] }),
    readResource: async ({ uri }) => response(uri, uri.endsWith('devices')
      ? { devices: [{ name: 'Desk', area: 'Studio', entities: [light] }] }
      : { action: 'entity.list', entities: [light], truncated: true }),
  }
  const features = await discover(server, resident, signal)
  const result = await snapshot(server, resident, features, signal)
  assert.equal(result.items[0].room, 'Studio')
  assert.equal(result.partial, true)
  assert.deepEqual(features.actions, actions)
  assert.deepEqual(actionsOf([{ name: 'execute', inputSchema: { oneOf: [{ properties: { action: { const: 'scene.activate' } } }] } }], 'execute'), ['scene.activate'])
})

test('scoped pages follow the same catalog, stop on cycles and reject foreign resources', async () => {
  for (const next of ['smarthome://entities/page/a_B', 'smarthome://cameras/camera.private']) {
    const seen = []
    const result = await catalog({ readResource: async ({ uri }) => {
      seen.push(uri)
      return response(uri, { entities: [row(`light.desk_${seen.length}`)], next_uri: next })
    } }, 'entities', signal)
    assert.equal(result.truncated, true)
    assert.equal(result.entities.length, next.includes('page/') ? 2 : 1)
    assert(!seen.includes('smarthome://cameras/camera.private'))
  }
})

test('guest and display hide private resources and controls even with broad config', () => {
  const entities = [light, row('person.one'), row('camera.one'), row('todo.private'), row('lock.entry', 'locked')]
  for (const mode of ['guest', 'display', undefined]) {
    const options = profile({ mode, controls: true, cameras: true, presence: true })
    const items = project({ entities }, null, options)
    assert.deepEqual(items.map(item => item.domain).sort(), mode === 'display' ? ['light'] : ['light', 'lock'])
    assert.deepEqual(controls(entity, actions, options), [])
  }
  const lock = project({ entities: [row('lock.entry', 'unknown')] }, null, resident)[0]
  assert.deepEqual(controls(lock, actions, resident), [])
  assert.match(overview([lock])[0][2], /unknown/)
})

test('resident controls require the action, target, known unit, capability and valid level', () => {
  const verbs = {
    light: ['turn_on', 'turn_off'], switch: ['turn_on', 'turn_off'], scene: ['activate'],
    climate: ['turn_on', 'turn_off', 'set_temperature'], fan: ['turn_on', 'turn_off', 'set_percentage'],
    media_player: ['turn_on', 'turn_off', 'play', 'pause', 'stop', 'volume_set'],
  }
  for (const [domain, names] of Object.entries(verbs)) {
    const item = project({ entities: [row(`${domain}.fixture`)] }, null, resident)[0]
    const approved = names.map(v => `${domain}.${v}`)
    assert.deepEqual([...new Set(controls(item, approved, resident).map(c => c.action))], approved)
    assert.deepEqual(controls({ ...item, actions: {} }, approved, resident), [])
    assert.deepEqual(controls({ ...item, state: 'unavailable' }, approved, resident), [])
    assert.deepEqual(controls(item, [], resident), [])
    if (domain === 'climate') assert.equal(controls(item, approved, { controls: true }).length, 2)
  }
  assert.equal(controls({ ...entity, actions: { 'light.turn_on': {} } }, actions, resident).length, 1)
  const [on, brightness] = controls({ ...entity, values: { brightness: 128 },
    actions: { 'light.turn_on': { field: 'brightness_pct', min: 10, max: 80, step: 5 } } }, actions, resident)
  assert.deepEqual(command(entity, on), { action: 'light.turn_on', input: { entity_id: 'light.desk' } })
  assert.equal(brightness.current, 50)
  for (const value of [0, 12, 100, NaN, Infinity]) assert.throws(() => command(entity, brightness, value))
})

test('fresh exact state check, acknowledgement, observation and uncertain outcomes never replay', async () => {
  for (const situation of ['observed', 'unverified', 'changed', 'unknown', 'aborted', 'revoked', 'wrong target']) {
    const calls = []
    const controller = new AbortController()
    const server = {
      async readResource({ uri }) {
        if (situation === 'revoked') throw Error('Denied')
        const before = situation === 'changed' ? { ...light, state: 'on' } : light
        return response(uri, { entities: [calls.length && situation === 'observed'
          ? { ...light, state: 'on', values: { brightness: 128 } } : before] })
      },
      async callTool(call) {
        calls.push(call)
        if (situation === 'unknown') throw Error('Connection lost')
        return { structuredContent: { acknowledged: true, action: 'light.turn_on',
          entity_id: situation === 'wrong target' ? 'light.other' : light.entity_id } }
      },
    }
    if (situation === 'aborted') controller.abort()
    const result = await send(server, entity, level, actions, resident, controller.signal, () => {})
    const stopped = ['changed', 'aborted', 'revoked'].includes(situation)
    assert.equal(result, stopped ? 'changed' : situation === 'wrong target' ? 'unknown' : situation)
    assert.equal(calls.length, stopped ? 0 : 1)
    if (!stopped) assert.deepEqual(calls[0], { name: 'execute', arguments: { action: 'light.turn_on',
      input: { entity_id: light.entity_id, brightness_pct: 50 } } })
  }
})

test('typed actions take precedence and uncertain writes never fall back to execute', async () => {
  const sent = []
  const server = {
    listResources: async () => ({ resources: [] }),
    listEvents: async () => ({ events: [] }),
    listTools: async () => ({ tools: [{ name: 'light_turn_on' }, { name: 'media_player_volume_set' },
      { name: 'execute', inputSchema: { properties: { action: { enum: actions } } } }] }),
    readResource: async ({ uri }) => response(uri, { entities: [light] }),
    callTool: async call => { sent.push(call); throw Error('Interrupted') },
  }
  const features = await discover(server, resident, signal)
  assert.deepEqual(features.direct, ['light.turn_on', 'media_player.volume_set'])
  assert.throws(() => command(entity, level, 0))
  assert.equal(await send(server, entity, level, features.actions, { ...resident, direct: features.direct },
    signal, () => {}), 'unknown')
  assert.deepEqual(sent, [{ name: 'light_turn_on', arguments: { entity_id: light.entity_id, brightness_pct: 50 } }])
})

test('history bounds and camera URI validation', async () => {
  const items = Array.from({ length: 15 }, (_, i) => ({ id: `sensor.${i}` }))
  const data = await history({ callTool: async ({ arguments: { input } }) => {
    assert.equal(input.entity_ids.length, 10)
    assert.equal(Date.parse(input.end) - Date.parse(input.start), 86400000)
    return { structuredContent: { history: [{ entity_id: 'sensor.absent', states: [{}] }] } }
  } }, items, 24, signal)
  assert.deepEqual(data, { points: [], partial: true })
  await assert.rejects(camera({}, { ...entity, camera_uri: 'smarthome://cameras/camera.other' }, signal), /No camera/)
})

test('a scoped resident sees 94 entities over two pages and reads exact history without tool access', async () => {
  const names = Array.from({ length: 94 }, (_, i) => `sensor.fixture_${i}`)
  const ids = names.map((name, i) => ({ ...row(name), area: i < 50 ? 'Lab' : 'Hall', actions: {}, history: true }))
  const reads = []
  const server = {
    listResources: async () => ({ resources: ['capabilities', 'entities', 'devices'].map(name => ({ uri: `smarthome://${name}` })) }),
    listEvents: async () => ({ events: [{ name: 'entity.state.changed', inputSchema: { required: ['entity_ids'] } }] }),
    listTools: async () => { throw Error('Denied') },
    listResourceTemplates: async () => ({ resourceTemplates: [{ uriTemplate: 'smarthome://history/{entity_id}/{start}/{end}' }] }),
    readResource: async ({ uri }) => {
      reads.push(uri)
      if (uri === 'smarthome://entities') return response(uri, { entities: ids.slice(0, 50), next_uri: `${uri}/page/key`, truncated: true })
      if (uri === 'smarthome://entities/page/key') return response(uri, { entities: ids.slice(50) })
      assert.match(uri, /^smarthome:\/\/history\/sensor\.fixture_0\/[^/]+%3A[^/]+\/[^/]+%3A[^/]+$/)
      return response(uri, { history: [{ entity_id: names[0], states: [{ state: 'off', last_changed: light.last_updated }] }] })
    },
  }
  const options = { ...resident, history: true }
  const caps = await discover(server, options, signal)
  assert.deepEqual(caps.actions, [])
  assert.equal(caps.stream, 'targets')
  assert.equal(caps.history, 'resource')
  const result = await snapshot(server, options, caps, signal)
  assert.equal(result.items.length, 94)
  assert.equal(result.partial, false)
  assert.equal(roomsOf(result.items, [{ order: 2 }])[0].name, 'Lab')
  const sample = await history(server, result.items.slice(0, 1), 1, signal, caps.history)
  assert.equal(sample.points[0].state, 'off')
  assert.equal(reads.length, 3)
})
