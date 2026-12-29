import test from 'node:test'
import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { cp, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { promisify } from 'node:util'
import { causes, owner, silences, trouble } from './src/causes.js'

const now = Date.now(), ago = ms => new Date(now - ms).toISOString()
const alert = (alertname, labels, extra) => ({ episode: `${alertname}-${JSON.stringify(labels)}`, state: 'active', silenced: false, silenced_by: [], starts_at: ago(2 * 864e5), labels: { alertname, severity: 'warning', ...labels }, ...extra })
const pod = (cluster, node, ns, name, by, extra) => ({ cluster, node, ns, name, uid: `${cluster}-${ns}-${name}`, status: 'Running', created: ago(9e8), owner: by, c: [['app', 'running', null, true, 0]], ...extra })
const machine = (cluster, name, memory, cpu = 20) => ({ id: `${cluster}/${name}`, cluster, name, now: { memory, cpu } })
const vector = rows => ({ mode: 'instant', result_type: 'vector', result: rows.map(([metric, value]) => ({ metric, value: { timestamp: ago(0), value: String(value) } })) })

const NAS = { instance: 'nas' }
const ALERTS = [
  alert('NodeFilesystemAlmostOutOfSpace', { ...NAS, severity: 'critical' }), alert('NodeFilesystemAlmostOutOfSpace', NAS),
  alert('NodeMemoryHighUtilization', { cluster: 'east', instance: 'oak' }), alert('NodeSwapHighUtilization', { cluster: 'east', instance: 'elm' }), alert('NodeMemoryHighUtilization', { cluster: 'east', instance: 'elm' }),
  alert('NodeDiskIOSaturation', { cluster: 'east', instance: 'elm', device: 'sda' }),
  alert('KubePodCrashLooping', { cluster: 'west', namespace: 'media', pod: 'player-6c749db69b-xwnv4', instance: '10.0.0.1:8080' }),
  alert('KubeDeploymentReplicasMismatch', { cluster: 'west', namespace: 'media', deployment: 'player', instance: '10.0.0.1:8080' }),
  alert('CephHealthWarning', { cluster: 'store', instance: '10.0.0.9:9283' }),
  alert('CertificateExpiresSoon', { cluster: 'west', service: 'web' }),
]
const READINGS = {
  disks: [[{ instance: 'nas', mountpoint: '/mnt/hdd1', fstype: 'xfs' }, 99.9], [{ instance: 'nas', mountpoint: '/mnt/hdd2', fstype: 'xfs' }, 93], [{ instance: 'nas', mountpoint: '/export/all', fstype: 'fuse.mergerfs' }, 95]],
  swap: [[{ cluster: 'east', instance: 'elm' }, 70]], busy: [[{ cluster: 'east', instance: 'elm', device: 'sda' }, 97]],
  health: [[{ cluster: 'store', k8s_cluster_name: 'west', name: 'RECENT_MGR_MODULE_CRASH', severity: 'HEALTH_WARN' }, 1]],
  ceph: [[{ cluster: 'store', k8s_cluster_name: 'west' }, .58]],
  osds: [[{ cluster: 'store', k8s_cluster_name: 'west', ceph_daemon: 'osd.0' }, 1], [{ cluster: 'store', k8s_cluster_name: 'west', ceph_daemon: 'osd.1' }, 0]],
}
const PODS = [
  pod('west', 'ash', 'media', 'player-6c749db69b-xwnv4', ['replica_set', 'player-6c749db69b'], { c: [['app', 'waiting', 'CrashLoopBackOff', false, 4155]] }),
  pod('west', 'ash', 'web', 'site-0', ['stateful_set', 'site']), pod('west', 'fir', 'web', 'site-1', ['stateful_set', 'site']),
  ...Array.from({ length: 24 }, (_, i) => pod('west', i % 3 ? 'fir' : 'ash', ['web', 'data', 'tools'][i % 3], `job-${i}`, ['daemon_set', `job-${i}`])),
  pod('east', 'oak', 'data', 'db-1', [null, null]), pod('east', 'elm', 'data', 'cache-0', ['stateful_set', 'cache']), pod('east', 'yew', 'web', 'edge', ['daemon_set', 'edge']),
  pod('east', 'yew', 'web', 'nightly', ['job', 'nightly'], { status: 'Succeeded' }), pod('east', 'yew', 'web', 'build', ['job', 'build'], { status: 'Failed', c: [['app', 'terminated', 'Error', false, 0]] }),
]
const NODES = [machine('west', 'ash', 50), machine('west', 'fir', 40), machine('east', 'oak', 91), machine('east', 'elm', 95), machine('east', 'yew', 32)]

test('alerts come down to what a person would fix, in words from real readings', () => {
  const pods = PODS.map(p => ({ ...p, bad: trouble(p), restarts: p.c[0][4] }))
  const list = causes({ alerts: ALERTS, nodes: NODES, pods, readings: READINGS })
  assert.deepEqual(list.map(c => [c.title, c.count]), [
    ['nas is full', 2], ['East is short of memory', 4], ['player keeps crashing', 2], ['Ceph has warnings', 1], ['Certificate expires soon', 1],
  ])
  const [disk, memory, work, ceph, other] = list
  assert.equal(disk.text, 'hdd1 has no space left. One more disk is above 90%.')
  assert.deepEqual(disk.pic.bars, [['1', 99.9], ['2', 93]])
  assert.equal(memory.text, 'elm and oak are above 90% and using swap. yew has room at 32%. The disk on elm is struggling too.')
  assert.equal(work.text, 'It has restarted 4,155 times on ash.')
  assert.deepEqual(work.restart, { cluster: 'west', kind: 'deployment', namespace: 'media', name: 'player' })
  assert.equal(ceph.text, 'West: a manager module crashed.')
  assert.deepEqual(ceph.pic.sets[0].osds, [true, false])
  assert.deepEqual([other.text, other.pic.n, other.pic.unit], ['On web, in West.', 2, 'day'])
})

test('causes still make sense when every reading is missing', () => {
  for (const c of causes({ alerts: ALERTS })) {
    assert(c.title && c.text, c.key)
    assert.doesNotMatch(`${c.title} ${c.text}`, /undefined|NaN|null|Infinity/)
  }
  assert.deepEqual(causes({ alerts: [alert('Odd', {}, { inhibited: true })] }), [])
})

test('silences match only their own cause, and the pods that replace it', () => {
  const list = causes({ alerts: ALERTS, pods: PODS }), work = list.find(c => c.type === 'work')
  const hits = (matchers, l) => matchers.every(({ name, operator, value }) => operator === '=' ? (l[name] ?? '') === value : RegExp(`^(?:${value})$`).test(l[name] ?? ''))
  for (const cause of list) for (const a of ALERTS) {
    assert.equal(silences(cause).some(m => hits(m, a.labels)), cause.alerts.includes(a), `${cause.key} and ${a.labels.alertname}`)
  }
  const next = { alertname: 'KubePodCrashLooping', cluster: 'west', namespace: 'media', pod: 'player-7d9f8b6c5d-aaaaa' }
  assert(silences(work).some(m => hits(m, next)))
  assert(!silences(work).some(m => hits(m, { ...next, namespace: 'other' })))
  assert(silences(causes({ alerts: [alert('NodeSwapHigh', { instance: 'a.b' })] })[0]).every(m => !hits(m, { alertname: 'NodeSwapHigh', instance: 'aXb' })))
})

test('pods know their owner and whether they are in trouble', () => {
  assert.deepEqual(owner(PODS[0]), { kind: 'deployment', name: 'player' })
  assert.deepEqual(owner(pod('w', 'n', 's', 'db-1', [null, null])), { name: 'db-1' })
  const state = (...c) => trouble(pod('w', 'n', 's', 'p', ['job', 'j'], { c: [c] }), now)
  assert.equal(state('a', 'running', null, false, 975), 'Crash loop')
  assert.equal(state('a', 'waiting', 'ImagePullBackOff', false, 0), 'Image pull back off')
  assert.equal(state('a', 'terminated', 'Completed', true, 0), '')
  assert.equal(state('a', 'terminated', 'Completed', false, 0), '')
  assert.equal(state('a', 'waiting', 'ContainerCreating', false, 0), '')
})

function host() {
  window.addEventListener('message', event => {
    if (event.data.type !== 'bridge.ready') return
    const { port1, port2 } = new MessageChannel()
    const memory = JSON.parse(sessionStorage.memory ?? '{}')
    event.source.postMessage({ type: 'bridge.initialize', servers: ['homelab'], memory, kept: sessionStorage.kept }, '*', [port2])
    port1.onmessage = async ({ data }) => {
      if (data.type === 'memory.set') sessionStorage.memory = JSON.stringify(Object.assign(memory, { [data.key]: data.value }))
      if (data.type === 'memory.keep') sessionStorage.kept = data.value
      if (data.type !== 'request') return
      const { id } = data
      try {
        const result = await window.request(data)
        if (!data.stream) return port1.postMessage({ type: 'result', id, resultJson: JSON.stringify(result) })
        window.changed = () => port1.postMessage({ type: 'notification', id, method: 'notifications/events/event', paramsJson: JSON.stringify({ name: 'status.changed', data: { section: 'alerts' } }) })
        port1.postMessage({ type: 'notification', id, method: 'notifications/events/active', paramsJson: '{}' })
      } catch (err) {
        port1.postMessage({ type: 'error', id, message: err.message })
      }
    }
  })
}

async function compile(t) {
  const root = import.meta.dirname
  const workspace = await mkdtemp(join(root, '.cluster-test-'))
  t.after(() => rm(workspace, { recursive: true, force: true }))
  await cp(join(root, 'src'), join(workspace, 'modules/root/src'), { recursive: true })
  const modules = { root: { shellId: 'svelte-v0', entry: 'src/App.svelte', imports: {}, exports: {}, config: {} } }
  await writeFile(join(workspace, 'input.json'), JSON.stringify({ shellId: 'svelte-v0', modules, root: 'root' }))
  await promisify(execFile)(process.execPath, [join(root, '../../builder/compile.mjs'), workspace, join(root, '../../shells')])
  return join(workspace, 'dist')
}

test('every view works on live readings, and Undo stops an action before it is sent', {
  skip: !process.env.PLAYWRIGHT_CORE,
}, async t => {
  const { chromium } = await import(process.env.PLAYWRIGHT_CORE)
  const dist = await compile(t)
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM })
  t.after(() => browser.close())
  const page = await browser.newPage({ viewport: { width: 390, height: 844 } })
  page.setDefaultTimeout(8000)
  const errors = []
  page.on('pageerror', err => errors.push(err.message))
  const html = (await readFile(join(dist, 'index.html'), 'utf8')).replace('<head>', `<head><base href="/">
    <script type="application/json" id="artifact-context">{"title":"Cluster"}</script>`)
  let route = '/'
  await page.route('**/*', r => {
    const path = new URL(r.request().url()).pathname, headers = { 'Access-Control-Allow-Origin': '*' }
    if (path.startsWith('/assets/')) return r.fulfill({ path: join(dist, path), headers })
    return r.fulfill({ contentType: 'text/html', headers, body: path === '/' ? `<script>(${host})()</script>
      <iframe style="position:fixed;inset:0;width:100%;height:100%;border:0" sandbox="allow-scripts allow-forms" src="${route === '/' ? '/app' : route}"></iframe>` : html })
  })

  // Real answers can stand in for the made-up ones: { uri or query: response }.
  const real = process.env.CLUSTER_DATA && JSON.parse(await readFile(process.env.CLUSTER_DATA, 'utf8'))
  let alerts = ALERTS, pods = PODS, broken = false, waking = Promise.resolve()
  const calls = [], silenced = []
  const reply = v => ({ contents: [{ text: JSON.stringify(v) }] })
  await page.exposeFunction('request', async data => {
    await waking
    const params = JSON.parse(data.paramsJson)
    if (data.stream) { assert.deepEqual(params, { name: 'status.changed', arguments: {} }); return true }
    if (data.method === 'resources/read') {
      const url = new URL(params.uri), path = url.host + url.pathname
      if (real) return reply(real[path])
      if (path === 'status/alerts') return reply({ result: { data: { items: alerts } } })
      if (path === 'grafana/silences') return reply({ items: silenced })
      if (path === 'kubernetes/clusters') return reply({ items: [{ name: 'east' }, { name: 'west' }] })
      if (path.endsWith('/logs')) { const input = JSON.parse(url.searchParams.get('input')); return reply({ result: { data: { text: `${input.instance} log of ${input.container}\nstarted` } } }) }
      const cluster = path.match(/^kubernetes\/clusters\/(\w+)\/workloads\/pod$/)[1]
      assert.match(url.searchParams.get('filter'), /container_statuses/)
      return reply({ result: pods.filter(p => p.cluster === cluster) })
    }
    assert.equal(data.method, 'tools/call')
    const { name, arguments: args } = params
    if (name !== 'grafana.promql.query') {
      calls.push([name, args])
      if (broken) return { isError: true, content: [{ type: 'text', text: 'Not allowed' }] }
      if (name === 'grafana.silence.create') {
        silenced.push({ silence_id: 'quiet', ends_at: new Date(Date.now() + args.duration_seconds * 1000).toISOString() })
        alerts = alerts.map(a => a.labels.instance === 'nas' ? { ...a, silenced: true, silenced_by: ['quiet'], state: 'suppressed' } : a)
      }
      return { structuredContent: { ok: true } }
    }
    const { query, start, end, step } = args
    if (step) {
      assert.equal(step, '15m')
      assert.equal(Date.parse(end) - Date.parse(start), 95 * 9e5)
      const kind = query.includes('Mem') ? 'memory' : 'cpu'
      if (real) return { structuredContent: { result: real[kind].map(r => ({ ...r, values: r.values.map((v, i) => ({ ...v, timestamp: new Date(Date.parse(start) + i * 9e5).toISOString() })) })) } }
      return { structuredContent: { mode: 'range', result: [...NODES, machine('', 'nas', 30, 5)].map(n => ({ metric: { ...(n.cluster && { cluster: n.cluster }), instance: n.name },
        values: Array.from({ length: 96 }, (_, i) => ({ timestamp: new Date(Date.parse(start) + i * 9e5).toISOString(), value: String(i === 95 ? n.now[kind] : Math.max(2, n.now[kind] - 12 + 9 * Math.sin(i / 9 + n.name.length))) })) })) } }
    }
    const kind = [['SwapFree', 'swap'], ['filesystem', 'disks'], ['disk_io', 'busy'], ['health_detail', 'health'], ['total_used', 'ceph'], ['osd_up', 'osds']].find(([part]) => query.includes(part))[1]
    return { structuredContent: real ? { result: real[kind] } : vector(READINGS[kind]) }
  })
  const ui = page.frameLocator('iframe')
  const control = (role, name, exact) => ui.getByRole(role, { name, exact })
  const shot = name => process.env.SHOTS && page.waitForTimeout(900).then(() => page.screenshot({ path: join(process.env.SHOTS, `cluster-${name}.png`) }))
  const until = async (what, check) => {
    const end = Date.now() + 9000
    while (!await check()) { if (Date.now() > end) assert.fail(`${what}: ${JSON.stringify(calls.slice(-3))}`); await page.waitForTimeout(40) }
  }
  await page.goto('https://cluster.test/')
  if (real) {
    await control('heading', /failing|All well/).waitFor()
    await shot('real-worlds')
    await ui.locator('.wo-bad').first().click()
    await page.waitForTimeout(500)
    await shot('real-world')
    await control('button', 'Rack').click(); await shot('real-rack')
    await control('button', 'Scope').click(); await shot('real-scope')
    const rows = ui.locator('.cs-row')
    for (let i = 1; i < await rows.count(); i++) { await rows.nth(i).locator('.name').click(); await shot(`real-scope-${i}`) }
    await page.setViewportSize({ width: 1440, height: 900 })
    await shot('real-scope-wide')
    await control('button', 'Rack').click(); await shot('real-rack-wide')
    await control('button', 'Worlds').click(); await shot('real-worlds-wide')
    return assert.deepEqual(errors, [])
  }

  // Worlds: into the failing pod, its logs, and a restart taken back
  await control('heading', '1 failing').waitFor()
  await shot('worlds')
  await control('button', /^player Crash loop on ash/).click()
  await ui.getByText('Crash loop. 4,155 restarts.').waitFor()
  await shot('world')
  await control('button', 'Logs').click()
  await ui.getByText('current log of app').waitFor()
  await control('button', 'Before the restart').click()
  await ui.getByText('previous log of app').waitFor()
  await shot('logs')
  await control('button', 'Close').click()
  await control('button', 'Restart').click()
  await ui.getByText('Restarting. 4,155 restarts.').waitFor()
  await control('button', 'Undo').click()
  await ui.getByText('Crash loop. 4,155 restarts.').waitFor()
  await control('button', 'All machines').click()
  await control('button', /^elm RAM 95%/).click()
  await control('heading', 'Elm').waitFor()

  // Find
  await control('button', 'Find a pod, and alerts').click()
  await control('searchbox', /Find/).fill('site fir')
  await shot('find')
  await control('button', /^site web on fir/).click()
  await control('heading', 'Fir').waitFor()

  // Rack
  await control('button', 'Rack').click()
  await control('button', 'elm, memory 95%').press('Enter')
  await control('button', 'CPU', true).click()
  await control('button', 'nas, CPU 5%').waitFor()
  await shot('rack')

  // Scope
  await control('button', 'Scope').click()
  await ui.getByText('hdd1 has no space left. One more disk is above 90%.').waitFor()
  await shot('scope')
  await page.waitForTimeout(300)
  assert.deepEqual(calls, [], 'nothing was sent before this')
  const track = await control('slider', 'Snooze nas is full').boundingBox()
  await page.mouse.click(track.x + track.width * .5, track.y + 20)
  await ui.getByText('Snoozed for 8 h').waitFor()
  await until('silence', () => calls.length === 1)
  assert.deepEqual(calls[0], ['grafana.silence.create', { duration_seconds: 28800, comment: 'Snoozed in Cluster: nas is full', matchers: [
    { name: 'alertname', operator: '=~', value: 'NodeFilesystemAlmostOutOfSpace' }, { name: 'cluster', operator: '=', value: '' }, { name: 'instance', operator: '=~', value: 'nas' }] }])
  await ui.getByText('behind 8 alerts').waitFor()
  await ui.getByText('player keeps crashing').click()
  await control('button', 'Restart').click()
  await until('restart', () => calls.length === 2)
  assert.deepEqual(calls[1], ['kubernetes.workload_restart', { cluster: 'west', kind: 'deployment', namespace: 'media', name: 'player' }])
  pods = pods.map(p => p.name.startsWith('player') ? { ...p, uid: 'new', name: 'player-6c749db69b-fresh', c: [['app', 'running', null, true, 0]] } : p)
  await shot('scope-quiet')
  broken = true
  await ui.getByText('Ceph has warnings').click()
  await control('slider', 'Snooze Ceph has warnings').press('ArrowRight')
  await ui.getByText('That did not snooze. Not allowed').waitFor()
  broken = false

  // News arrives by itself, and the last view and an old link still open the right thing
  alerts = [...alerts, alert('NodeFilesystemAlmostOutOfSpace', { cluster: 'west', instance: 'fir' }, { episode: 'fresh' })]
  await page.evaluate(() => window.changed())
  await ui.getByText('fir is running out of space').waitFor()
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.reload()
  await ui.getByText('nas is full').first().waitFor()
  await shot('scope-wide')
  await control('button', 'Worlds').click()
  await control('heading', 'All well').waitFor()
  await shot('worlds-wide')
  route = '/alerts/fresh'
  await page.reload()
  await ui.getByText('One disk alert, but no reading of how full the disks are.').waitFor()

  // Until Homelab answers, the page shows the last readings and changes nothing
  await until('kept', () => page.evaluate(() => sessionStorage.kept?.includes('fresh')))
  let wake
  waking = new Promise(resolve => { wake = resolve })
  route = '/'
  const before = calls.length
  await page.reload()
  await control('button', 'Scope').click()
  await ui.getByText('fir is running out of space').click()
  await ui.getByText('Connecting', { exact: true }).waitFor()
  await shot('kept')
  await ui.getByRole('slider', { name: /^Snooze/ }).first().press('ArrowRight')
  await ui.getByText('Still connecting').waitFor()
  assert.equal(calls.length, before)
  wake()
  await until('live', async () => !await ui.getByText('Connecting', { exact: true }).count())
  assert.deepEqual(errors, [])
})
