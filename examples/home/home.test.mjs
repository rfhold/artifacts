import test from 'node:test'
import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { cp, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { promisify } from 'node:util'
import { grouped, history, inventory, stateText } from './src/smarthome.js'
import { canComplete, changeTask, taskList, taskLists, validSummary } from './src/tasks.js'

const signal = new AbortController().signal
const response = (uri, value) => ({ contents: [{ uri, mimeType: 'application/json', text: JSON.stringify(value) }] })
const row = (id, state = 'off', extra) => ({ entity_id: id, state, last_updated: '2026-01-01T00:00:00Z', ...extra })

test('the inventory follows its own pages and refuses anything else', async () => {
  const server = next => ({ reads: [], async readResource({ uri }) {
    this.reads.push(uri)
    return response(uri, { entities: [row(`light.lamp_${this.reads.length}`), { entity_id: 'bad id', state: 'on' }], next_uri: this.reads.length === 1 ? next : undefined })
  } })
  const paged = server('smarthome://entities/page/a_B')
  assert.deepEqual((await inventory(paged, signal)).map(r => r.entity_id), ['light.lamp_1', 'light.lamp_2'])
  for (const next of ['smarthome://cameras/camera.private', 'smarthome://entities']) {
    const hostile = server(next)
    await assert.rejects(inventory(hostile, signal))
    assert.deepEqual(hostile.reads, ['smarthome://entities'])
  }
})

test('history reads one exact day of one entity in time order', async () => {
  let asked
  const { points } = await history({ readResource: async ({ uri }) => {
    asked = uri
    return response(uri, { history: [
      { entity_id: 'sensor.other', states: [{ state: '9', last_changed: '2026-01-01T00:00:00Z' }] },
      { entity_id: 'sensor.heat', states: [{ state: '2', last_changed: '2026-01-01T02:00:00Z' }, { state: '1', last_changed: '2026-01-01T01:00:00Z' }] },
    ] })
  } }, 'sensor.heat', 24, signal)
  assert.deepEqual(points.map(p => p.state), ['1', '2'])
  const [start, end] = asked.split('/').slice(-2).map(part => Date.parse(decodeURIComponent(part)))
  assert.equal(end - start, 864e5)
})

test('states read as words and every device lands in one group', () => {
  assert.equal(stateText(row('binary_sensor.a', 'on', { device_class: 'door' })), 'Open')
  assert.equal(stateText(row('sensor.a', '71.26', { unit_of_measurement: '°F' })), '71.3°F')
  assert.equal(stateText(row('light.a', 'unavailable')), 'Offline')
  const groups = grouped([row('light.a'), row('lock.b', 'locked'), row('sensor.x1c_bed_temperature', '20'), row('camera.c'), row('sensor.odd', '1')])
  assert.deepEqual(groups.map(g => [g.name, g.rows.length]), [['Doors', 1], ['Printer', 1], ['Lights and switches', 1], ['System', 1]])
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

const HOUSE = {
  ceil: 'light.ceiling', table: 'light.table', f1: 'light.floor', f2: 'light.reading', couch: 'light.couch', tree: 'light.tree', kn: 'light.kitchen', x1c: 'light.printer', out: 'light.yard',
  up: 'climate.up', down: 'climate.down', front: 'lock.front', back: 'lock.back', charger: 'switch.charger', power: 'sensor.charger', weather: 'weather.home', closet: 'binary_sensor.closet',
}

async function compile(t) {
  const root = import.meta.dirname
  const workspace = await mkdtemp(join(root, '.home-test-'))
  t.after(() => rm(workspace, { recursive: true, force: true }))
  await cp(join(root, 'src'), join(workspace, 'modules/root/src'), { recursive: true })
  const modules = { root: { shellId: 'svelte-v0', entry: 'src/App.svelte', imports: {}, exports: {}, config: { house: HOUSE } } }
  await writeFile(join(workspace, 'input.json'), JSON.stringify({ shellId: 'svelte-v0', modules, root: 'root' }))
  await promisify(execFile)(process.execPath, [join(root, '../../builder/compile.mjs'), workspace, join(root, '../../shells')])
  return join(workspace, 'dist')
}

function host() {
  window.addEventListener('message', event => {
    if (event.data.type !== 'bridge.ready') return
    const { port1, port2 } = new MessageChannel()
    const memory = JSON.parse(sessionStorage.memory ?? '{}')
    event.source.postMessage({ type: 'bridge.initialize', servers: ['home'], memory, kept: sessionStorage.kept }, '*', [port2])
    port1.onmessage = async ({ data }) => {
      if (data.type === 'memory.set') sessionStorage.memory = JSON.stringify(Object.assign(memory, { [data.key]: data.value }))
      if (data.type === 'memory.keep') sessionStorage.kept = data.value
      if (data.type !== 'request') return
      const { id } = data
      try {
        const result = await window.request(data)
        if (!data.stream) return port1.postMessage({ type: 'result', id, resultJson: JSON.stringify(result) })
        window.changed = change => port1.postMessage({ type: 'notification', id, method: 'notifications/events/event', paramsJson: JSON.stringify({ data: change }) })
        port1.postMessage({ type: 'notification', id, method: 'notifications/events/active', paramsJson: '{}' })
      } catch (err) {
        port1.postMessage({ type: 'error', id, message: err.message })
      }
    }
  })
}

// Set PLAYWRIGHT_CORE to the playwright-core entry point with Chromium installed, and SHOTS to keep screenshots.
test('every view works the live house without confirmations', { skip: !process.env.PLAYWRIGHT_CORE }, async t => {
  const { chromium } = await import(process.env.PLAYWRIGHT_CORE)
  const dist = await compile(t)
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM })
  t.after(() => browser.close())
  const page = await browser.newPage({ viewport: { width: 390, height: 844 } })
  page.setDefaultTimeout(5000)
  const errors = []
  page.on('pageerror', err => errors.push(err.message))
  const html = (await readFile(join(dist, 'index.html'), 'utf8')).replace('<head>', `<head><base href="/">
    <script type="application/json" id="artifact-context">{"title":"Home"}</script>`)
  await page.route('**/*', route => {
    const path = new URL(route.request().url()).pathname
    const headers = { 'Access-Control-Allow-Origin': '*' }
    if (path.startsWith('/assets/')) return route.fulfill({ path: join(dist, path), headers })
    return route.fulfill({ contentType: 'text/html', headers, body: path === '/' ? `<script>(${host})()</script>
      <iframe style="position:fixed;inset:0;width:100%;height:100%;border:0" sandbox="allow-scripts allow-forms" src="/app"></iframe>` : html })
  })

  const rows = new Map(), calls = []
  let broken = false, waking = Promise.resolve()
  const put = (id, state, extra) => rows.set(id, { ...rows.get(id), entity_id: id, state, availability: state === 'unavailable' ? 'unavailable' : 'available', last_updated: new Date().toISOString(), ...extra })
  const dims = { 'light.turn_on': { field: 'brightness_pct', min: 1, max: 100, step: 1 }, 'light.turn_off': {} }
  const lights = { ceiling: 0, table: 80, floor: 75, reading: 0, couch: 45, kitchen: 60, printer: 90, yard: 0 }
  for (const [name, v] of Object.entries(lights)) put(`light.${name}`, v ? 'on' : 'off', { friendly_name: `${name[0].toUpperCase()}${name.slice(1)} lamp`, actions: dims, values: v ? { brightness: v * 2.55 } : {} })
  put('light.tree', 'unavailable', { friendly_name: 'Tree', actions: {}, values: {} })
  for (const id of ['climate.up', 'climate.down']) put(id, 'heat', { friendly_name: 'Thermostat', values: { temperature: 70, current_temperature: 68 }, actions: { 'climate.set_temperature': { field: 'temperature', min: 55, max: 85, step: 1 }, 'climate.turn_off': {}, 'climate.turn_on': {} } })
  put('lock.front', 'locked', { friendly_name: 'Front lock', actions: {} })
  put('lock.back', 'unlocked', { friendly_name: 'Back lock', actions: { 'lock.lock': {}, 'lock.unlock': {} } })
  put('switch.charger', 'off', { friendly_name: 'Car charger', actions: { 'switch.turn_on': {}, 'switch.turn_off': {} } })
  put('sensor.charger', '0', { friendly_name: 'Charger power', device_class: 'power', unit_of_measurement: 'W' })
  put('weather.home', 'snowy', { friendly_name: 'Forecast' })
  put('binary_sensor.closet', 'on', { friendly_name: 'Closet door', device_class: 'door' })
  put('media_player.den', 'playing', { friendly_name: 'Den speaker', values: { volume_level: .4 }, actions: { 'media_player.pause': {}, 'media_player.volume_set': { field: 'volume_level', min: 0, max: 1 } } })
  put('scene.movie', '2026-01-01T00:00:00Z', { friendly_name: 'Movie', actions: { 'scene.activate': {} } })
  put('scene.sleep', '2026-01-02T00:00:00Z', { friendly_name: 'Sleep', actions: { 'scene.activate': {} } })
  let list = { owner: 'home_assistant', entity_id: 'todo.house', revision: 'A'.repeat(43), actions: { 'todo.add_item': {}, 'todo.complete_item': {} }, items: [{ uid: 'a', summary: 'Change the filter', status: 'needs_action' }] }
  await page.exposeFunction('request', async data => {
    await waking
    const params = JSON.parse(data.paramsJson)
    if (data.stream) {
      assert.deepEqual(params, { name: 'entity.state.changed', arguments: { entity_ids: [...rows.keys()].sort() } })
      return true
    }
    if (data.method === 'resources/read') {
      const { uri } = params
      if (uri === 'smarthome://entities') return response(uri, { entities: [...rows.values()] })
      if (uri === 'smarthome://notifications') return response(uri, { notifications: [{ title: 'Low battery', message: 'Yard sensor', observed_at: new Date().toISOString() }] })
      if (uri === todo) return response(uri, { owner: 'home_assistant', lists: [{ entity_id: 'todo.house', uri: `${todo}/todo.house`, availability: 'available', friendly_name: 'House jobs', actions: list.actions }] })
      if (uri === `${todo}/todo.house`) return response(uri, list)
      const id = uri.split('/')[3], now = Date.now()
      assert.match(uri, /^smarthome:\/\/history\//)
      return response(uri, { history: [{ entity_id: id, states: [{ state: 'idle', last_changed: new Date(now - 864e5).toISOString() }, { state: 'playing', last_changed: new Date(now - 36e5).toISOString() }] }] })
    }
    assert.equal(data.method, 'tools/call')
    const { name, arguments: { entity_id: id, ...args } } = params
    calls.push([name, id, args])
    if (broken) return { isError: true, content: [{ type: 'text', text: 'Failed' }] }
    if (name === 'light_turn_on') put(id, 'on', { values: { brightness: (args.brightness_pct ?? 50) * 2.55 } })
    if (name === 'light_turn_off') put(id, 'off', { values: {} })
    if (name === 'climate_set_temperature') put(id, 'heat', { values: { ...rows.get(id).values, temperature: args.temperature } })
    if (name === 'scene_activate') put(id, new Date().toISOString())
    if (name.startsWith('switch_turn_')) put(id, name.slice(12))
    if (name.startsWith('lock_')) put(id, name === 'lock_lock' ? 'locked' : 'unlocked')
    if (name === 'todo_complete_item') list = { ...list, revision: 'B'.repeat(43), items: [] }
    return { structuredContent: { acknowledged: true, action: name.replace(/^(climate|light|lock|media_player|scene|switch|todo)_/, '$1.'), entity_id: id, owner: 'home_assistant', pending: true, effects_verified: false } }
  })
  const ui = page.frameLocator('iframe')
  const control = (role, name) => ui.getByRole(role, { name })
  const until = async (what, check) => {
    const end = Date.now() + 8000
    while (!await check()) { if (Date.now() > end) assert.fail(`${what}: ${JSON.stringify(calls.slice(-4))}`); await page.waitForTimeout(40) }
  }
  const sent = (...call) => until(call.join(' '), () => calls.some(c => JSON.stringify(c) === JSON.stringify(call)))
  const shot = name => process.env.SHOTS && page.waitForTimeout(700).then(() => page.screenshot({ path: join(process.env.SHOTS, `home-${name}.png`) }))
  const drag = async (target, dx, dy = 0) => {
    const b = await target.boundingBox()
    await page.mouse.move(b.x + b.width / 2, b.y + b.height / 2)
    await page.mouse.down()
    await page.mouse.move(b.x + b.width / 2 + dx, b.y + b.height / 2 + dy, { steps: 8 })
    await page.mouse.up()
  }
  await page.goto('https://home.test/')

  // House
  await control('button', 'Kitchen, 60%').waitFor()
  await control('button', 'Entry, Closet open').waitFor()
  await shot('house')
  await control('button', /^Bedroom, Off/).press('Enter')
  await sent('light_turn_on', 'light.ceiling', {})
  await control('button', 'Kitchen, 60%').press('Enter')
  await sent('light_turn_off', 'light.kitchen', {})
  await drag(control('button', /^Entry/), -60)
  await until('dimmed', () => calls.some(([name, id, { brightness_pct: v }]) => name === 'light_turn_on' && id === 'light.table' && v < 80))
  await control('slider', 'Upstairs heat').press('ArrowRight')
  await control('slider', 'Upstairs heat').press('ArrowRight')
  await sent('climate_set_temperature', 'climate.up', { temperature: 72 })
  assert.equal(calls.filter(([, id]) => id === 'climate.up').length, 1, 'steps settle into one call')

  // Locks: one that only reports, one that also turns
  await control('button', /^Front door, Locked$/).click()
  await ui.getByText('This app can show the locks but not turn them').waitFor()
  await control('button', /^Back door, Unlocked/).click()
  await sent('lock_lock', 'lock.back', {})
  await control('button', /^Back door, Locked/).click()
  await ui.getByText('Hold to unlock', { exact: true }).waitFor()
  assert(!calls.some(([name]) => name === 'lock_unlock'))
  const back = await control('button', /^Back door/).boundingBox()
  await page.mouse.move(back.x + 40, back.y + 20)
  await page.mouse.down()
  await sent('lock_unlock', 'lock.back', {})
  await page.mouse.up()

  // Changes made elsewhere appear at once
  put('light.yard', 'on', { values: { brightness: 255 } })
  await page.evaluate(change => window.changed(change), { entity_id: 'light.yard', state: 'on', values: { brightness: 255 }, availability: 'available', observed_at: new Date().toISOString() })
  await control('button', 'Yard, 100%').waitFor()

  // Pads
  await control('button', 'Pads').click()
  await control('button', /^Car charger/).click()
  await sent('switch_turn_on', 'switch.charger', {})
  const draws = async state => { put('sensor.charger', state); await page.evaluate(change => window.changed(change), { entity_id: 'sensor.charger', state, availability: 'available', observed_at: new Date().toISOString() }) }
  await draws('3')
  await ui.getByText('On, not charging').waitFor()
  await draws('1430')
  await ui.getByText('Charging 1.4 kW').waitFor()
  await shot('pads')
  await control('button', /^Doors/).click()
  await ui.getByRole('heading', { name: 'Doors' }).waitFor()
  await ui.getByText('Closet door').waitFor()
  await shot('doors')
  await control('button', /^Close$/).click()

  // Mixer
  await control('button', 'Mixer').click()
  await control('button', 'Movie').click()
  await sent('scene_activate', 'scene.movie', {})
  await ui.getByRole('heading', { name: 'Movie' }).waitFor()
  await shot('mixer')
  broken = true
  await control('slider', 'Reading lamp').press('ArrowUp')
  await ui.getByText('Reading lamp didn’t respond').waitFor()
  broken = false
  await until('restored', async () => await control('slider', 'Reading lamp').getAttribute('aria-valuenow') === '0')

  // Everything
  await control('button', 'Tasks, sensors and settings').click()
  await ui.getByText('Low battery').waitFor()
  await control('button', /Change the filter/).click()
  await until('task done', () => list.items.length === 0)
  await ui.getByText('Nothing to do').waitFor()
  await control('button', /Den speaker/).click()
  await ui.getByText('1 change', { exact: true }).waitFor()
  await control('button', 'Pause').click()
  await sent('media_player_pause', 'media_player.den', {})
  await shot('everything')
  await control('button', /^Close$/).click()

  // The last view and the learned scene come back
  await page.reload()
  await ui.getByText('Drag across to draw the light').waitFor()
  await page.setViewportSize({ width: 1440, height: 900 })
  await control('button', 'House').click()
  await shot('wide')

  // Until the house answers, the page shows how it was and switches nothing
  let wake
  waking = new Promise(resolve => { wake = resolve })
  const before = calls.length
  await page.reload()
  await ui.getByText(/^As of .*connecting/).waitFor()
  await shot('kept')
  await control('button', /^Back door/).click()
  await ui.getByText('Still connecting').waitFor()
  await control('button', /^Bedroom/).press('Enter')
  await page.waitForTimeout(600)
  assert.equal(calls.length, before)
  wake()
  await until('live', async () => !await ui.getByText(/^As of/).count())
  await control('button', /^Bedroom/).press('Enter')
  await until('switched', () => calls.length > before)
  assert.deepEqual(errors, [])
})
