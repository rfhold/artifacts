import test from 'node:test'
import assert from 'node:assert/strict'
import { actionsOf, camera, catalog, discover, history, overview, profile, project, roomsOf, snapshot, stateSubscription, streamRecovery } from './src/home.js'
import { command, controls, send } from './src/controls.js'
import { canComplete, changeTask, taskList, taskLists, validSummary } from './src/tasks.js'

const resident = profile({ mode: 'resident', controls: true, temperatureUnit: '°C' })
const signal = new AbortController().signal
const row = (id, state = 'off') => ({ entity_id: id, state, state_uri: `smarthome://states/${id}`, last_updated: '2026-01-01T00:00:00Z' })
const response = (uri, value) => ({ contents: [{ uri, mimeType: 'application/json', text: JSON.stringify(value) }] })
const light = row('light.desk')
const entity = project({ entities: [light] }, null, resident)[0]
const actions = ['light.turn_on', 'light.turn_off', 'lock.unlock', 'home_assistant.restart']
const level = controls(entity, actions, resident).find(choice => choice.field)

test('a new interruption during recovery requires a later snapshot', async () => {
  let stale = false
  const recovery = streamRecovery(value => { stale = value })
  recovery.interrupt()
  const read = Promise.resolve().then(recovery.begin())
  recovery.interrupt()
  await read
  assert.equal(stale, true)
  recovery.begin()()
  assert.equal(stale, false)
})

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

const todo = 'smarthome://todo'
const tools = ['todo_add_item', 'todo_complete_item']
const target = { entity_id: 'todo.fixture', uri: `${todo}/todo.fixture`, availability: 'available',
  friendly_name: 'Tasks', actions: { 'todo.add_item': {}, 'todo.complete_item': {} } }
const task = { uid: 'a', summary: 'Example', status: 'needs_action' }
const initial = { owner: 'home_assistant', entity_id: target.entity_id, revision: 'A'.repeat(43),
  actions: target.actions, items: [task] }

function fixture() {
  return {
    catalog: { owner: 'home_assistant', lists: [target] },
    list: initial, calls: [], reads: [],
    async readResource({ uri }) {
      this.reads.push(uri)
      if (uri === todo) return response(uri, this.catalog)
      if (uri === target.uri) return response(uri, this.list)
      throw Error('Unexpected resource')
    },
    async callTool(call) {
      this.calls.push(call)
      const add = call.name === 'todo_add_item'
      this.list = { ...initial, revision: 'B'.repeat(43), items: add
        ? [task, { ...task, uid: 'b', summary: call.arguments.summary }] : [{ ...task, status: 'completed' }] }
      return { structuredContent: { owner: initial.owner, entity_id: target.entity_id,
        action: add ? 'todo.add_item' : 'todo.complete_item', acknowledged: true, pending: true, effects_verified: false } }
    },
  }
}
const load = async server => taskList(server, (await taskLists(server, signal))[0], signal)

test('native list and inbox discovery require explicit resident opt-in, separate from controls', async () => {
  for (const mode of ['guest', 'display', 'resident', undefined]) {
    for (const enabled of [true, false, 'true']) {
      const options = profile({ mode, tasks: enabled, notifications: enabled })
      const valid = mode === 'resident' && enabled === true
      const reads = []
      const server = {
        listResources: async () => ({ resources: ['capabilities', 'todo', 'notifications'].map(name => ({ uri: `smarthome://${name}` })) }),
        listEvents: async () => ({ events: [] }),
        listTools: async () => ({ tools: [...tools, 'execute', 'todo_delete_item'].map(name => ({ name })) }),
        readResource: async ({ uri }) => {
          reads.push(uri)
          return response(uri, { notifications: [{ id: '1', title: null, message: 'old' }, { id: '2', title: '<b>', message: 'new' }] })
        },
      }
      const caps = await discover(server, options, signal)
      assert.equal(caps.tasks, valid)
      assert.deepEqual(caps.taskTools, valid ? tools : [])
      assert.equal(caps.notifications, valid)
      assert.deepEqual(caps.actions, [])
      const data = await snapshot(server, options, caps, signal)
      assert.deepEqual(reads, valid ? ['smarthome://notifications'] : [])
      assert.deepEqual(data.messages?.map(entry => entry.id), valid ? ['2', '1'] : undefined)
      assert.deepEqual(project({ entities: [row('todo.private')] }, null, options), [])
    }
  }
})

test('state subscriptions use unique bounded ordinary entities and no resume parameters', () => {
  const items = [entity, entity, { id: 'camera.one', domain: 'camera' }, { id: 'todo.one', domain: 'todo' },
    { id: 'person.one', group: 'presence' }, { id: 'sensor.other', domain: 'sensor' }]
  assert.deepEqual(stateSubscription(items, 'targets'),
    { name: 'entity.state.changed', arguments: { entity_ids: ['light.desk', 'sensor.other'] } })
  assert.equal(stateSubscription([], 'targets'), null)
  assert.equal(stateSubscription(items, false), null)
  const ids = Array.from({ length: 280 }, (_, n) => ({ id: `sensor.fixture_${n}`, domain: 'sensor' }))
  assert.equal(stateSubscription(ids, 'targets').arguments.entity_ids.length, 256)
})

test('native lists validate owner, exact links, revision, statuses, unique IDs and limits', async () => {
  const server = fixture()
  server.catalog = { ...server.catalog, lists: [{ ...target, uri: 'smarthome://todo/todo.other' }] }
  await assert.rejects(load(server))
  assert.deepEqual(server.reads, [todo])
  for (const change of [{ owner: 'other' }, { entity_id: 'todo.other' }, { revision: '' },
    { items: [task, task] }, { items: [{ ...task, status: 'deleted' }] },
    { items: [{ ...task, uid: 'a'.repeat(257) }] }, { items: Array(257).fill(task) }]) {
    const server = fixture()
    server.list = { ...initial, ...change }
    await assert.rejects(load(server))
  }
  assert(validSummary('é'.repeat(128)))
  for (const text of [' ', '\n', 'two\nlines', 'a\tb', 'é'.repeat(129)]) assert(!validSummary(text))
})

test('only authorized actions on exact pending, unambiguous items reach typed tools', async () => {
  for (const change of [{ summary: 'Added' }, { uid: 'a' }]) {
    const server = fixture()
    const list = await load(server)
    let dispatched = 0
    const result = await changeTask(server, list, tools, change, signal, () => dispatched++)
    assert.equal(dispatched, 1)
    assert.equal(result.status, 'observed')
    assert.deepEqual(server.calls, [{ name: change.uid ? 'todo_complete_item' : 'todo_add_item',
      arguments: { entity_id: target.entity_id, expected_revision: initial.revision, ...change } }])
    assert.deepEqual(server.reads, [todo, target.uri, target.uri, target.uri])
    assert.equal(result.list.revision, 'B'.repeat(43))
  }
  const server = fixture()
  server.list = { ...initial, items: [task, { uid: 'b', summary: task.uid, status: 'completed' }] }
  const list = await load(server)
  for (const uid of ['a', 'b', 'missing']) assert(!canComplete(list, uid))
  for (const change of [{ uid: 'a' }, { uid: 'b' }, { summary: '' }]) {
    await changeTask(server, list, tools, change, signal, assert.fail)
  }
  await changeTask(server, list, [], { summary: 'Add' }, signal, assert.fail)
  server.list = { ...initial, actions: {} }
  await changeTask(server, list, tools, { summary: 'Add' }, signal, assert.fail)
  assert.deepEqual(server.calls, [])
})

test('stale revisions refresh before dispatch; rejected and uncertain writes refresh without replay', async () => {
  for (const scenario of ['preflight', 'not_allowed', 'revision_conflict', 'timeout', 'mutation_outcome_unknown', 'pending', 'wrong target']) {
    const server = fixture()
    const list = await load(server)
    const changed = { ...initial, revision: 'B'.repeat(43), items: [] }
    if (scenario === 'preflight') server.list = changed
    server.callTool = async call => {
      server.calls.push(call)
      server.list = changed
      if (scenario === 'timeout') throw Error('Disconnected')
      if (['pending', 'wrong target'].includes(scenario)) return { structuredContent: {
        acknowledged: true, pending: true, owner: initial.owner, action: 'todo.add_item',
        entity_id: scenario === 'pending' ? target.entity_id : 'todo.other' } }
      return { isError: true, structuredContent: { error: { code: scenario } } }
    }
    const result = await changeTask(server, list, tools, { summary: 'Add' }, signal, () => {})
    assert.equal(result.status, ['preflight', 'not_allowed', 'revision_conflict'].includes(scenario)
      ? 'changed' : scenario === 'pending' ? 'pending' : 'unknown')
    assert.equal(result.list.revision, changed.revision)
    assert.equal(server.calls.length, scenario === 'preflight' ? 0 : 1)
  }
})

test('cancellation stops a preflight and preserves uncertainty after dispatch', async () => {
  for (const before of [true, false]) {
    const server = fixture()
    const list = await load(server)
    const controller = new AbortController()
    if (before) controller.abort()
    server.callTool = async call => {
      server.calls.push(call)
      controller.abort()
      throw Error('Page closed')
    }
    const result = await changeTask(server, list, tools, { uid: task.uid }, controller.signal, () => {})
    assert.equal(result.status, before ? 'changed' : 'unknown')
    assert.equal(server.calls.length, before ? 0 : 1)
  }
})
