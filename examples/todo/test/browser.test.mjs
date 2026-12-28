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
  window.addEventListener('message', event => {
    if (event.data.type !== 'bridge.ready') return
    const { port1, port2 } = new MessageChannel()
    event.source.postMessage({ type: 'bridge.initialize', servers: ['todo', 'artifacts'] }, '*', [port2])
    port1.onmessage = async ({ data }) => {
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

// Set PLAYWRIGHT_CORE to the playwright-core entry point with Chromium installed.
test('paired Todo uses the bridge for task changes, reminder previews and independent timers', {
  skip: !process.env.PLAYWRIGHT_CORE,
}, async t => {
  const { chromium } = await import(process.env.PLAYWRIGHT_CORE)
  const dist = await compile(t)
  const browser = await chromium.launch()
  t.after(() => browser.close())
  const page = await browser.newPage({ viewport: { width: 375, height: 812 } })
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
  const rows = new Map()
  const reminders = new Map()
  let revision = 0
  let denied = false
  const put = ({ id, fields }) => {
    const row = { id, fields, revision: String(++revision) }
    rows.set(id, row)
    return row
  }
  put({ id: 'legacy', fields: { completed: false, title: 'Legacy task' } })
  const ctx = {
    store: () => ({
      get: id => rows.get(id), create: put, update: put,
      find: () => ({ records: [...rows.values()], nextCursor: '' }),
    }),
    events: { emit() {} },
  }
  await page.exposeFunction('request', data => {
    if (data.method === 'subscriptions/listen') {
      assert.equal(data.alias, 'artifacts')
      assert.deepEqual(JSON.parse(data.paramsJson).notifications.resourceSubscriptions,
        [`artifacts://stores/${storeId}/collections/todos`])
      return true
    }
    if (data.method === 'tools/call') {
      assert.equal(data.alias, 'todo')
      if (denied) throw Error('Access revoked')
      const { name, arguments: input } = JSON.parse(data.paramsJson)
      return ({ create_task: create, complete_task: complete, update_task: update, list_tasks: list })[name](ctx, input)
        .then(structuredContent => ({ structuredContent }))
    }
    if (data.method === 'listSubscriptions') return [{ id: 'new-todos', notification: { body: '{{after.title}}' } }]
    if (data.method === 'requestPermission') return 'denied'
    assert.equal(data.method, 'intent')
    const [{ op, definition, id: key, revision, after }] = data.args
    if (op === 'list') return [...reminders.values()]
    if (op === 'preview') return { occurrences: [definition.trigger.at] }
    if (op === 'history') return [{ scheduledAt: Date.now(), outcome: 'fired', receipts: [{ status: 'accepted' }] }]
    if (['snooze', 'pause', 'resume', 'cancel'].includes(op)) {
      const item = reminders.get(key)
      assert.equal(item.revision, revision)
      item.revision++
      item.status = op === 'pause' ? 'paused' : op === 'cancel' ? 'cancelled' : 'active'
      if (op === 'snooze') {
        item.nextAt = Date.now() + parseInt(after) * (after.endsWith('m') ? 60_000 : 1000)
      }
      return item
    }
    assert.equal(op, 'create')
    const { id, trigger } = definition
    const row = { id, definition, revision: 1, status: 'active', nextAt: trigger.at || Date.now() + parseInt(trigger.after) * 1000 }
    reminders.set(id, row)
    return row
  })
  await page.goto('https://todo.test/')
  const ui = page.frameLocator('iframe')
  const button = name => ui.getByRole('button', { name, exact: true })
  const selected = ui.locator('li[aria-current=true]')
  await selected.getByText('Legacy task').waitFor()
  await button('Turn off new task notifications').waitFor()
  await button('Hide titles on this device').waitFor()
  await create(ctx, { title: 'From client', idempotencyKey: 'client' })
  await page.evaluate(() => window.changed())
  await ui.getByText('From client').waitFor()
  await selected.getByText('Remind me').click()
  await button('Preview time').click()
  await button('Save reminder').click()
  await selected.getByText('Personal reminder').waitFor()
  const reminder = [...reminders.values()][0]
  assert.equal(reminder.definition.task.id, 'legacy')
  assert.equal(reminder.definition.action.notify.url, '/todos/legacy')
  await button('Enable alerts here').click()
  await ui.getByText(/Allow browser notifications/).waitFor()
  assert.equal(reminders.size, 1)
  await button('Start focus').click()
  await button('Add timer').click()
  await ui.getByText('Timer · 1500s').waitFor()
  assert.equal(reminders.size, 3)
  assert.equal(await ui.locator('body').evaluate(() => document.documentElement.scrollWidth <= innerWidth), true)
  const focus = ui.locator('.reminder').filter({ hasText: 'Focus session' })
  await focus.getByText('Pause').click()
  await focus.getByText('Resume').click()
  await focus.getByText('+5 min').click()
  await focus.getByText('Snooze 10 min').click()
  await focus.getByText('History').click()
  await focus.getByText(/fired · accepted/).waitFor()
  assert.equal(reminders.get('focus').revision, 5)
  assert.ok(Math.abs(reminders.get('focus').nextAt - Date.now() - 600_000) < 5000)
  await focus.getByText('Cancel').click()
  await focus.waitFor({ state: 'detached' })
  assert.equal(reminders.get('focus').status, 'cancelled')
  assert.equal([...reminders.values()].at(-1).status, 'active')
  await selected.getByText('Change time').click()
  await button('Preview time').click()
  put({ id: 'legacy', fields: { title: 'Updated', completed: false } })
  await page.evaluate(() => window.changed())
  await ui.getByText(/task or reminder changed/).waitFor()
  assert.ok(await button('Save reminder').isDisabled())
  await button('Close').click()
  await selected.getByText('Edit').click()
  assert.ok(await ui.getByLabel('Edit task').evaluate(input => document.activeElement === input))
  await ui.getByLabel('Edit task').fill('My draft')
  put({ id: 'legacy', fields: { title: 'Remote edit', completed: false } })
  await page.evaluate(() => window.changed())
  await ui.getByText(/Your draft remains/).waitFor()
  assert.equal(await ui.getByLabel('Edit task').inputValue(), 'My draft')
  await button('Cancel').first().click()
  await ui.getByRole('checkbox', { name: 'Remote edit' }).click()
  await button('Completed').click()
  await ui.getByText('Remote edit').waitFor()
  await button('Next occurrence').click()
  await selected.getByText('Remote edit').waitFor()
  assert.equal(rows.get('legacy').fields.completed, true)
  assert.equal(rows.size, 3)
  const linkedId = [...rows.keys()].at(-1)
  rows.delete(linkedId)
  await page.evaluate(() => window.changed())
  await ui.getByText(/no longer exists/).waitFor()
  denied = true
  await page.evaluate(() => window.changed())
  await ui.getByText(/Access revoked/).waitFor()
  assert.equal(await ui.getByText('From client').count(), 0)
  assert.deepEqual(errors, [])
})
