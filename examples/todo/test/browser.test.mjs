import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { cp, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { promisify } from 'node:util'
import test from 'node:test'
import manifest from '../artifact.json' with { type: 'json' }
import create from '../server/create.js'
import complete from '../server/complete.js'
import list from '../server/list.js'
import remove from '../server/delete.js'
import update from '../server/update.js'

const storeId = manifest.stores.tasks.id

async function compile(t) {
  const root = join(import.meta.dirname, '..')
  const workspace = await mkdtemp(join(root, '.todo-test-'))
  t.after(() => rm(workspace, { recursive: true, force: true }))
  const shellId = 'solid-v0'
  const modules = {
    root: { shellId, entry: 'src/App.tsx', imports: { feedback: 'feedback' }, exports: {}, config: { storeId } },
    feedback: { shellId: 'svelte-v0', entry: 'src/App.svelte', imports: {}, exports: { '.': 'src/index.js' } },
  }
  await cp(join(root, 'src'), join(workspace, 'modules/root/src'), { recursive: true })
  await cp(join(root, '../feedback/src'), join(workspace, 'modules/feedback/src'), { recursive: true })
  await writeFile(join(workspace, 'input.json'), JSON.stringify({ shellId, modules, root: 'root' }))
  await promisify(execFile)(process.execPath, [join(root, '../../builder/compile.mjs'), workspace, join(root, '../../shells')])
  return join(workspace, 'dist')
}

function host() {
  window.sent = []
  window.addEventListener('message', event => {
    if (event.data.type !== 'bridge.ready') return
    const { port1, port2 } = new MessageChannel()
    const memory = JSON.parse(sessionStorage.memory ?? '{}')
    event.source.postMessage({ type: 'bridge.initialize', servers: ['todo', 'artifacts'], memory }, '*', [port2])
    port1.onmessage = async ({ data }) => {
      if (data.type === 'memory.set') sessionStorage.memory = JSON.stringify({ ...memory, [data.key]: data.value })
      if (!['device', 'request'].includes(data.type)) return
      const { id } = data
      try {
        const result = await window.request(data)
        if (data.stream) {
          window.changed = () => port1.postMessage({ type: 'notification', id, method: 'notifications/resources/updated', paramsJson: '{}' })
          port1.postMessage({ type: 'notification', id, method: 'notifications/subscriptions/acknowledged', paramsJson: '{}' })
          return
        }
        port1.postMessage({ type: 'result', id, resultJson: JSON.stringify(result) })
      } catch (err) {
        port1.postMessage({ type: 'error', id, message: err.message })
      }
    }
  })
}

// Set PLAYWRIGHT_CORE to the playwright-core entry point with Chromium installed, and SHOTS to keep screenshots.
test('every view works on live tasks and reminders without confirmations', {
  skip: !process.env.PLAYWRIGHT_CORE,
}, async t => {
  const { chromium } = await import(process.env.PLAYWRIGHT_CORE)
  const dist = await compile(t)
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM })
  t.after(() => browser.close())
  const page = await browser.newPage({ viewport: { width: 390, height: 844 } })
  page.setDefaultTimeout(5000)
  const errors = []
  page.on('pageerror', err => errors.push(err.message))
  const html = (await readFile(join(dist, 'index.html'), 'utf8')).replace('<head>', `<head>
    <base href="/">
    <script>window.__artifactsPwa = true</script>
    <script type="application/json" id="artifact-context">{"title":"Todo"}</script>`)
  await page.route('**/*', route => {
    const path = new URL(route.request().url()).pathname
    const headers = { 'Access-Control-Allow-Origin': '*' }
    if (path.startsWith('/assets/')) return route.fulfill({ path: join(dist, path), headers })
    const body = path === '/' ? `<script>(${host})()</script>
      <iframe style="position:fixed;inset:0;width:100%;height:100%;border:0" sandbox="allow-scripts allow-forms" src="/todos/legacy"></iframe>` : html
    return route.fulfill({ body, contentType: 'text/html', headers })
  })
  const rows = new Map(), reminders = new Map()
  let revision = 0, broken = false
  const put = ({ id, fields }) => {
    const row = { id, fields, revision: String(++revision) }
    rows.set(id, row)
    return row
  }
  const seed = (id, title) => put({ id, fields: { title, completed: false } })
  seed('call', 'Call the vet')
  seed('legacy', 'Water the plants')
  seed('milk', 'Buy milk')
  const ctx = {
    store: () => ({
      get: id => rows.get(id), create: put, update: put, delete: ({ id }) => rows.delete(id),
      find: () => ({ records: [...rows.values()], nextCursor: '' }),
    }),
    events: { emit(_, { taskId }) {
      for (const r of reminders.values()) if (r.definition.task.id === taskId) Object.assign(r, { status: 'finished', nextAt: null, revision: r.revision + 1 })
    } },
  }
  await page.exposeFunction('request', async data => {
    if (data.method === 'subscriptions/listen') {
      assert.deepEqual(JSON.parse(data.paramsJson).notifications.resourceSubscriptions, [`artifacts://stores/${storeId}/collections/todos`])
      return true
    }
    if (data.method === 'tools/call') {
      const { name, arguments: input } = JSON.parse(data.paramsJson)
      if (broken && name !== 'list_tasks') throw Error('Access revoked')
      const structuredContent = await ({ create_task: create, complete_task: complete, delete_task: remove, update_task: update, list_tasks: list })[name](ctx, input)
      return { structuredContent }
    }
    if (data.method === 'listSubscriptions') return []
    if (data.method === 'requestPermission' || data.method === 'permission') return 'granted'
    if (data.method === 'subscribe') return {}
    assert.equal(data.method, 'intent')
    const [{ op, definition, id = definition?.id, revision }] = data.args
    if (op === 'list') return [...reminders.values()]
    const prior = reminders.get(id)
    if (op === 'create' ? prior : prior?.revision !== revision) throw Error('Reminder changed')
    assert.ok(['create', 'update', 'cancel'].includes(op), op)
    const row = op === 'cancel' ? { ...prior, status: 'cancelled', nextAt: null } : { id, definition, status: 'active', nextAt: definition.trigger.at ?? Date.now() + 60_000 }
    row.revision = (prior?.revision ?? 0) + 1
    reminders.set(id, row)
    return row
  })
  await page.goto('https://todo.test/')
  const ui = page.frameLocator('iframe')
  const button = name => ui.getByRole('button', { name, exact: true })
  const until = async (what, check) => {
    for (let i = 0; i < 60; i++) { if (check()) return; await page.waitForTimeout(50) }
    assert.fail(`${what}: ${JSON.stringify([[...rows.values()], [...reminders.values()]])}`)
  }
  const task = title => [...rows.values()].find(r => r.fields.title === title)
  const minutes = id => { const r = [...reminders.values()].find(r => r.definition.task.id === id); return r?.nextAt && Math.round((r.nextAt - Date.now()) / 60_000) }
  const shot = async name => process.env.SHOTS && page.screenshot({ path: join(process.env.SHOTS, `todo-${name}.png`) })
  const drag = async (from, to) => {
    await page.mouse.move(...from); await page.mouse.down()
    await page.mouse.move((from[0] + to[0]) / 2, (from[1] + to[1]) / 2, { steps: 5 }); await page.mouse.move(...to, { steps: 5 })
    await page.mouse.up()
  }
  const box = async target => target.boundingBox()

  // Scope: a link picks its task, the dots set its time, and a tap finishes it.
  await ui.locator('.sc-row.on').getByText('Water the plants').waitFor()
  const track = await box(ui.locator('.sc-row.on .sc-track'))
  await page.mouse.click(track.x + track.width * 5 / 14, track.y + track.height / 2)
  await until('slide to 25 minutes', () => minutes('legacy') === 25)
  assert.equal([...reminders.values()][0].definition.action.notify.title, 'Water the plants')
  const add = ui.getByLabel('Add a task')
  await add.fill('Stretch in 20m')
  await add.press('Enter')
  await until('quick add', () => minutes(task('Stretch')?.id) === 20)
  await shot('scope')
  await button('Finish Water the plants').click()
  await until('finish', () => rows.get('legacy').fields.completed)
  await button('Undo').click()
  await until('undo', () => !rows.get('legacy').fields.completed && minutes('legacy') === 25)
  await ui.locator('.sc-row').getByText('Buy milk').click()
  await ui.locator('.sc-row.on').getByText('Buy milk').click()
  await ui.getByLabel('Task name').fill('Buy oat milk')
  await ui.getByLabel('Task name').press('Enter')
  await until('rename', () => rows.get('milk').fields.title === 'Buy oat milk')
  await ui.locator('.sc-row.on').getByRole('button', { name: 'Delete' }).click()
  await until('delete', () => !rows.has('milk'))
  await button('Undo').click()
  await until('restore', () => task('Buy oat milk'))
  seed('remote', 'From an agent')
  await page.evaluate(() => window.changed())
  await ui.getByText('From an agent').waitFor()

  // Dial: drag a row onto three o'clock's side of the ring.
  await button('Dial').click()
  const ring = await box(ui.locator('.di-stage canvas')), row = await box(ui.locator('.di-row').filter({ hasText: 'Call the vet' }).locator('.handle'))
  await drag([row.x + row.width / 2, row.y + row.height / 2], [ring.x + ring.width / 2 + Math.min(ring.width, ring.height) / 2 - 30, ring.y + ring.height / 2])
  await until('drop on the ring', () => minutes('call') > 0)
  const dropped = new Date([...reminders.values()].find(r => r.definition.task.id === 'call').nextAt)
  assert.equal(dropped.getHours() % 12, 3)
  await shot('dial')

  // Deck: swipe the front card away.
  await button('Deck').click()
  const before = [...rows.values()].filter(r => r.fields.completed).length
  const card = await box(ui.locator('.de-card'))
  await drag([card.x + 80, card.y + 60], [card.x + 300, card.y + 60])
  await until('swipe right', () => [...rows.values()].filter(r => r.fields.completed).length === before + 1)
  await page.waitForTimeout(600)
  await shot('deck')

  // Pads: tap to finish and tap again to reopen.
  await button('Pads').click()
  const pad = ui.getByRole('checkbox').filter({ hasText: 'From an agent' })
  await pad.click()
  await until('light a pad', () => rows.get('remote').fields.completed)
  await page.waitForTimeout(600)
  await shot('pads')
  await pad.click()
  await until('unlight a pad', () => !rows.get('remote').fields.completed)

  // Tape: pull a chip up onto the day.
  await button('Tape').click()
  const chip = await box(ui.locator('.ta-chip').filter({ hasText: 'From an agent' }))
  const tape = await box(ui.locator('.ta-view'))
  await drag([chip.x + 14, chip.y + chip.height / 2], [chip.x + 60, tape.y + 260])
  await until('drop on the tape', () => minutes('remote') > 30)
  await shot('tape')

  // A failed save says so and puts the task back.
  broken = true
  await ui.locator('.ta-task .mark').first().click()
  await ui.getByText('Access revoked').waitFor()
  await until('nothing lost', () => [...rows.values()].filter(r => r.fields.completed).length === before + 1)
  broken = false
  await button('Done tasks and settings').click()
  await shot('done')
  const reopen = ui.getByRole('button', { name: /^Reopen/ }).first()
  await reopen.click()
  await until('reopen', () => [...rows.values()].every(r => !r.fields.completed))
  await button('Tell me about new tasks').click()
  await button('Close').click()
  assert.equal(await ui.locator('body').evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)

  // The last view comes back, on a wide screen too.
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.reload()
  await ui.locator('.ta-tape').waitFor()
  await shot('tape-wide')
  assert.deepEqual(errors, [])
})
