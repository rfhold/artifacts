import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { promisify } from 'node:util'
import { createLive } from '../packages/dot/live.ts'
import { duration, recurrencePreview } from '../packages/dot/clock.ts'
import { plot, nearest } from '../packages/dot/series.ts'
import { hitTest, project, zoom } from '../packages/dot/spatial.ts'
import { progress } from '../packages/dot/motion.ts'

const imports = `
  import { icons } from 'shell:dot'
  import { Dial, Range, Segmented, Switch } from 'shell:controls'
  import { Sparkline, Gauge } from 'shell:charts'
  import { DurationDial } from 'shell:time'
  import { live } from 'shell:live'
  import { mcp } from 'shell:bridge'
  import { intents } from 'shell:intents'
  import { directionalFocus, shortcuts } from 'shell:input'
  import { playback } from 'shell:media'
  import { scrollShelf } from 'shell:layout'
  import { floorPlan } from 'shell:spatial'
  import { toast, confirm } from 'shell:feedback'
  import { reducedMotion } from 'shell:motion'
  import { navigation } from 'shell:navigation'
  window.dot = { icons, live, mcp, intents, playback, scrollShelf, floorPlan, toast, confirm,
    directionalFocus, shortcuts, navigation, reducedMotion }
`
function interaction(solid) {
  const value = solid ? 'value()' : 'value'
  const markup = `<main data-dot="" class="dot-panel">
    <h1>Dot fixture</h1>
    <Switch label="Light" value={${value} > 0} onChange={on => setValue(on ? 40 : 0)} />
    <Dial label="Level" value={${value}} onChange={setValue} />
    <Segmented label="Fan" value="low" options={[{value:"low",label:"Low"},{value:"high",label:"High"}]} onChange={() => {}} />
    <DurationDial label="Timer" value={60} pending onChange={() => {}} />
    <Range label="Limit" value={${value}} onChange={setValue} />
    <Sparkline label="Samples" points={[{time:0,value:0},{time:2,value:null},{time:3,value:4}]} />
    <Gauge label="Battery" value={${value}} />
  </main>`
  return solid ? `${imports}
    import { createSignal } from 'solid-js'
    export default function App() {
      const [value,setValue] = createSignal(0)
      return ${markup}
    }` : `<script>
      ${imports}
      let value = $state(0)
      function setValue(next) { value = next }
    </script>${markup}`
}

for (const shellId of ['solid-v0', 'svelte-v0']) {
  test(`${shellId} bundles the same Dot controls and optional imports`, async t => {
    const solid = shellId === 'solid-v0'
    const entry = solid ? 'App.tsx' : 'App.svelte'
    const workspace = await mkdtemp(join(tmpdir(), 'dot-'))
    t.after(() => rm(workspace, { recursive: true, force: true }))
    const root = 'app'
    const modules = { app: { shellId, entry, imports: {}, exports: {} } }
    await mkdir(join(workspace, 'modules', root), { recursive: true })
    await writeFile(join(workspace, 'modules', root, entry), interaction(solid))
    await writeFile(join(workspace, 'input.json'), JSON.stringify({ shellId, root, modules }))
    await promisify(execFile)(process.execPath, [
      join(import.meta.dirname, 'compile.mjs'), workspace, join(import.meta.dirname, '../shells'),
    ])
    const dist = join(workspace, 'dist')
    const assets = join(dist, 'assets')
    const names = await readdir(assets)
    const code = await readFile(join(assets, names.find(name => name.endsWith('.js'))), 'utf8')
    assert.match(code, /Dot fixture/)
    assert.match(code, /notifications\/events\/heartbeat/)
    assert.match(code, /enableDelivery/)
    assert.match(await readFile(join(assets, names.find(name => name.endsWith('.css'))), 'utf8'), /DotDisplay/)
    assert.equal(names.filter(name => name.endsWith('.txt')).length, 2)
    if (process.env.DOT_PLAYWRIGHT) await browser(t, dist)
  })
}

async function browser(t, dist) {
  const { chromium } = await import(process.env.DOT_PLAYWRIGHT)
  const engine = await chromium.launch()
  t.after(() => engine.close())
  const page = await engine.newPage({ hasTouch: true, viewport: { width: 360, height: 740 }, reducedMotion: 'reduce' })
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  await page.route('**/*', async route => {
    const { origin, pathname } = new URL(route.request().url())
    if (origin !== 'https://fixture.test' || !/^\/(assets\/[\w.-]+)?$/.test(pathname)) return route.abort()
    return route.fulfill({ path: join(dist, pathname === '/' ? 'index.html' : pathname) })
  })
  page.setDefaultTimeout(3000)
  await page.goto('https://fixture.test/')
  assert.deepEqual(errors, [])
  const toggle = page.getByRole('switch')
  const level = page.getByRole('slider', { name: 'Level' })
  await page.keyboard.press('Tab')
  assert.ok(await toggle.evaluate(el => el === document.activeElement))
  await page.keyboard.press('Space')
  await page.waitForFunction(() => document.querySelector('[aria-label="Level"]').value === '40')
  await level.press('ArrowRight')
  assert.equal(await level.inputValue(), '41')
  await page.getByRole('button', { name: 'Increase Level' }).tap()
  assert.equal(await level.inputValue(), '42')
  await page.locator('.dot-dial').first().tap({ position: { x: 60, y: 10 } })
  assert.equal(await level.inputValue(), '50')
  assert.ok(await page.getByRole('slider', { name: 'Timer' }).isDisabled())
  await page.getByRole('slider', { name: 'Samples time' }).press('ArrowLeft')
  assert.match(await page.locator('figcaption').textContent(), /Unavailable/)
  await page.locator('summary').tap()
  await page.getByRole('listitem').first().waitFor()
  assert.equal(await page.getByRole('listitem').count(), 3)
  await page.evaluate(() => {
    const root = document.querySelector('main')
    window.decision = window.dot.confirm(root, 'Apply changes?')
  })
  await page.keyboard.press('Escape')
  assert.equal(await page.evaluate(() => window.decision), false)
  await page.evaluate(() => {
    const root = document.querySelector('main')
    window.dot.toast(root, 'Changes saved', () => { window.undone = true })
    const plan = window.dot.floorPlan([{ label: 'Room', id: 'r', x: 0, y: 0, width: 100, height: 50 }],
      id => { window.room = id })
    root.append(plan.svg, plan.list)
  })
  await page.getByRole('button', { name: 'Undo' }).tap()
  assert.ok(await page.evaluate(() => window.undone))
  await page.getByRole('button', { name: 'Room' }).press('Enter')
  assert.equal(await page.evaluate(() => window.room), 'r')
  assert.equal(await page.evaluate(() => window.dot.reducedMotion()), true)
  await page.emulateMedia({ forcedColors: 'active' })
  await page.addStyleTag({ content: 'html { font-size: 200% }' })
  for (const [width, height] of [[360, 740], [740, 360]]) {
    await page.setViewportSize({ width, height })
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
  }
  await page.evaluate(() => window.dot.navigation.push('/detail'))
  await page.goBack()
  await page.waitForFunction(() => window.dot.navigation.current() === '/')
  assert.equal(await level.inputValue(), '50')
  const client = await page.context().newCDPSession(page)
  async function heap() {
    await client.send('HeapProfiler.collectGarbage')
    return (await client.send('Runtime.getHeapUsage')).usedSize
  }
  const before = await heap()
  const measurements = await page.evaluate(async () => {
    const { mcp, navigation, live } = window.dot
    let active = 0, peak = 0, starts = 0
    mcp.server = () => ({
      streamEvents(_, { signal }) {
        return new ReadableStream({
          start(controller) {
            starts++
            peak = Math.max(peak, ++active)
            signal.addEventListener('abort', () => { active--; controller.close() })
            controller.enqueue({ method: 'notifications/events/active', params: { cursor: 'fixture' } })
          },
        })
      },
      async readResource() { return 1 },
    })
    const resource = live.resource({ server: 'demo', uri: 'demo://n', refreshOn: { event: 'change' } })
    let stop
    const leave = navigation.subscribe(route => {
      stop?.()
      if (route === '/detail') stop = resource.subscribe(() => {})
    })
    const started = performance.now()
    for (let i = 0; i < 20; i++) {
      navigation.push('/detail')
      await new Promise(requestAnimationFrame)
      navigation.replace('/')
      await new Promise(requestAnimationFrame)
    }
    leave()
    return { active, peak, starts, msPerFrame: (performance.now() - started) / 40,
      firstPaintMs: performance.getEntriesByName('first-contentful-paint')[0]?.startTime }
  })
  assert.equal(measurements.active, 0)
  assert.equal(measurements.peak, 1)
  assert.equal(measurements.starts, 20)
  t.diagnostic(JSON.stringify({ ...measurements, heapBefore: before, heapAfter: await heap() }))
  assert.deepEqual(errors, [])
}

test('each hidden or revoked playback session stops only its own source', async () => {
  const { playback } = await import('../packages/dot/media.ts')
  const doc = new EventTarget()
  const media = () => ({ ownerDocument: doc, controls: false, pause() {}, load() {}, removeAttribute() {} })
  const a = media(), b = media()
  const revoke = new AbortController()
  const first = playback(a, revoke.signal), second = playback(b)
  let stopped = 0
  const source = () => ({ getTracks: () => [{ stop() { stopped++ } }] })
  first.attach(source())
  second.attach(source())
  assert.ok(a.controls && b.controls)
  revoke.abort()
  assert.equal(stopped, 1)
  assert.equal(a.controls, false)
  assert.ok(b.srcObject)
  assert.throws(() => first.attach(source()), /unavailable/)
  doc.hidden = true
  doc.dispatchEvent(new Event('visibilitychange'))
  assert.equal(stopped, 2)
  assert.equal(b.srcObject, null)
  second.dispose()
  assert.equal(stopped, 2)
})

test('chart gaps, time zones, zoom anchors and hit testing preserve zero and boundaries', () => {
  const points = [{ time: 0, value: 0 }, { time: 1, value: null }, { time: 4, value: 10 }]
  const { samples, path } = plot(points)
  assert.equal(samples[0].y, 76)
  assert.equal(samples[1].x, 75)
  assert.equal(samples[1].y, null)
  assert.equal(path.match(/M/g).length, 2)
  assert.equal(nearest(points, 3), 2)
  assert.equal(nearest([], 0), -1)
  assert.equal(progress(12, 0, 10), 1)
  assert.equal(duration(3661), '01:01:01')
  const repeated = recurrencePreview([Date.UTC(2026, 10, 1, 5, 30), Date.UTC(2026, 10, 1, 6, 30)], 'America/New_York', 'en-US')
  assert.notEqual(repeated[0].label, repeated[1].label)
  const anchor = { x: 50, y: 30 }
  const start = { x: 4, y: 8, scale: 1 }
  assert.deepEqual(project(zoom(start, anchor, 2), anchor), project(start, anchor))
  const room = { id: 'a', label: 'A', x: 0, y: 0, width: 50, height: 50 }
  assert.equal(hitTest([room], anchor), undefined)
  assert.equal(hitTest([room], room), room)
})

const flush = () => new Promise(resolve => setImmediate(resolve))
test('live snapshot follows the checkpoint, coalesces races, resumes and clears on revocation', async t => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] })
  const reads = [], streams = []
  const server = {
    streamEvents(params, { signal }) {
      return new ReadableStream({ start(controller) { streams.push({ params, signal, controller }) } })
    },
    readResource(params, { signal }) {
      return new Promise((resolve, reject) => reads.push({ params, signal, resolve, reject }))
    },
  }
  const scope = new AbortController()
  const live = createLive({ server: () => server })
  const resource = live.resource({ server: 'test', uri: 'fixture://value', signal: scope.signal,
    refreshOn: { event: 'changed' }, staleMs: 100 })
  const updates = []
  const stop = resource.subscribe(state => updates.push(state.value))
  const second = resource.subscribe(() => {})
  assert.equal(streams.length, 1)
  assert.equal(reads.length, 0)
  const notify = (name, params) => streams.at(-1).controller.enqueue({ method: `notifications/events/${name}`, params })
  notify('active', { cursor: 'a' })
  await flush()
  t.mock.timers.tick(32)
  assert.equal(reads.length, 1)
  notify('event', { cursor: 'b' })
  notify('event', { cursor: 'c' })
  await flush()
  reads[0].resolve(12)
  await flush()
  t.mock.timers.tick(32)
  assert.equal(reads.length, 2)
  assert.ok(updates.includes(12))
  assert.equal(resource.current().freshness, 'stale')
  reads[1].resolve(0)
  await flush()
  assert.equal(resource.current().value, 0)
  assert.equal(resource.current().freshness, 'fresh')
  t.mock.timers.tick(100)
  assert.equal(resource.current().freshness, 'stale')
  const action = resource.action(() => Promise.reject(Error('Unknown outcome')))
  assert.equal(resource.current().pending, 1)
  await assert.rejects(action, /Unknown outcome/)
  t.mock.timers.tick(32)
  assert.equal(resource.current().pending, 0)
  assert.equal(reads.length, 3)
  reads[2].resolve(1)
  await flush()
  streams[0].controller.close()
  await flush()
  t.mock.timers.tick(500)
  assert.equal(streams[1].params.cursor, 'c')
  notify('active', { truncated: true, cursor: 'd' })
  await flush()
  t.mock.timers.tick(32)
  assert.equal(reads.length, 4)
  stop()
  assert.equal(streams[1].signal.aborted, false)
  scope.abort()
  assert.ok(streams[1].signal.aborted)
  assert.ok(reads[3].signal.aborted)
  reads[3].resolve(2)
  await flush()
  assert.equal(resource.current().value, undefined)
  assert.equal(resource.current().connection, 'closed')
  second()
})

test('live tears down on final unsubscribe and rejects a denied read without retry', async () => {
  const calls = []
  const server = { readResource: (_, { signal }) => new Promise((resolve, reject) => calls.push({ signal, resolve, reject })) }
  const resource = createLive({ server: () => server }).resource({ server: 'test', uri: 'fixture://item' })
  for (let i = 0; i < 20; i++) {
    const off = resource.subscribe(() => {})
    off()
    assert.equal(calls[i].signal.aborted, true)
  }
  resource.subscribe(() => {})
  calls[0].resolve('old')
  calls.at(-1).reject(Error('Permission denied'))
  await flush()
  assert.equal(resource.current().connection, 'closed')
  assert.equal(resource.current().value, undefined)
  assert.equal(calls.length, 21)
})
