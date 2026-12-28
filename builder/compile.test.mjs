import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import { cp, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'
import { promisify } from 'node:util'
import { runInNewContext } from 'node:vm'
import { mcp, notifications } from '../shells/bridge/index.mjs'

const shells = join(import.meta.dirname, '../shells')
const compiler = join(import.meta.dirname, 'compile.mjs')

test('shell bridge pins the host, preserves integers and cancels calls and streams', async t => {
  const frame = new EventTarget()
  const origin = 'https://configuration.test'
  const { port1: host, port2: child } = new MessageChannel()
  const messages = []
  const next = () => new Promise(resolve => host.once('message', resolve))
  globalThis.window = frame
  globalThis.document = { referrer: `${origin}/` }
  t.after(() => {
    host.close()
    child.close()
    delete globalThis.window
    delete globalThis.document
  })
  frame.parent = frame
  await assert.rejects(mcp.ready(), /Configuration/)
  frame.parent = { postMessage: (...args) => messages.push(args) }
  frame.__artifactsPwa = true
  assert.equal(notifications.permission(), 'unsupported')
  await assert.rejects(notifications.listSubscriptions(), /installed app/)
  const ready = mcp.ready()
  assert.deepEqual(messages, [[{ type: 'bridge.ready' }, origin]])
  function initialize(source, origin, alias) {
    frame.dispatchEvent(Object.assign(new Event('message'), {
      source, origin, ports: [child], data: { type: 'bridge.initialize', servers: [alias] },
    }))
  }
  initialize(frame, origin, 'wrong source')
  initialize(frame.parent, 'https://other.test', 'wrong origin')
  initialize(frame.parent, origin, 'local')
  await ready
  assert.deepEqual(mcp.servers(), ['local'])
  assert.equal((await next()).type, 'bridge.initialized')
  const server = mcp.server('local')
  const result = server.callTool({ name: 'test', arguments: { n: 9223372036854775807n } })
  const call = await next()
  assert.equal(call.method, 'tools/call')
  assert.equal(call.paramsJson, '{"name":"test","arguments":{"n":9223372036854775807}}')
  host.postMessage({ type: 'result', id: call.id, resultJson: call.paramsJson })
  assert.equal((await result).arguments.n, 9223372036854775807n)

  const controller = new AbortController()
  const read = server.listTools({}, { signal: controller.signal })
  const list = await next()
  controller.abort()
  await assert.rejects(read, { name: 'AbortError' })
  assert.deepEqual(await next(), { type: 'cancel', id: list.id })

  const stream = server.streamEvents({ name: 'changes', cursor: null })
  const request = await next()
  assert.equal(request.paramsJson, '{"name":"changes","cursor":null}')
  host.postMessage({ type: 'notification', id: request.id, method: 'active', paramsJson: '{}' })
  for await (const event of stream) {
    assert.deepEqual(event, { method: 'active', params: {} })
    break
  }
  assert.deepEqual(await next(), { type: 'cancel', id: request.id })
  const pending = server.discover()
  await next()
  host.postMessage({ type: 'bridge.close' })
  await assert.rejects(pending, /closed/)
})

test('paired shell pins the build for MCP, notifications and disconnect', async t => {
  const { mcp, notifications, disconnect } = await import('../shells/bridge/index.mjs?paired')
  const calls = []
  const subscription = { endpoint: 'https://push.test/example' }
  const pushManager = {
    async subscribe(options) {
      assert.equal(options.userVisibleOnly, true)
      assert.deepEqual([...options.applicationServerKey], [251, 255])
      return { toJSON: () => subscription }
    },
  }
  const frame = {
    __artifactsPwa: true, __artifactBuild: 'build-1', PushManager: class {},
    Notification: { permission: 'default', async requestPermission() { return this.permission = 'granted' } },
  }
  globalThis.window = frame.parent = frame
  navigator.serviceWorker = {
    async register(url, options) {
      assert.equal(url, '/_pwa/worker.js')
      assert.equal(options.scope, '/')
    },
    ready: Promise.resolve({ pushManager }),
  }
  t.after(() => {
    delete globalThis.window
    delete navigator.serviceWorker
  })
  let streamSignal
  t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(options.method, 'POST')
    assert.equal(options.credentials, 'same-origin')
    assert.equal(options.headers['Content-Type'], 'application/json')
    assert.equal(options.headers['X-Artifact-Build'], 'build-1')
    const body = JSON.parse(options.body)
    calls.push([url, body])
    switch (url) {
      case '/_pwa/session': return Response.json({ servers: ['artifacts'] })
      case '/_pwa/call': return Response.json({ resultJson: body.paramsJson })
      case '/_pwa/stream':
        streamSignal = options.signal
        return new Response(new ReadableStream({
          start(controller) {
            for (const chunk of ['\n{"method":', '"active","paramsJson":"{}"}\n']) {
              controller.enqueue(new TextEncoder().encode(chunk))
            }
            streamSignal.addEventListener('abort', () => controller.close())
          },
        }))
      case '/_pwa/key': return Response.json({ key: '-_8' })
      case '/_pwa/list': return Response.json({ rules: [{ id: 'todo' }] })
      default: return new Response(null, { status: 204 })
    }
  })
  await mcp.ready()
  const server = mcp.server('artifacts')
  await assert.rejects(mcp.server('other').discover(), /Unbound/)
  const params = { n: 9223372036854775807n }
  assert.deepEqual(await server.callTool(params), params)
  assert.deepEqual(calls.at(-1), ['/_pwa/call', {
    alias: 'artifacts', method: 'tools/call', paramsJson: '{"n":9223372036854775807}',
  }])
  const reader = server.streamEvents({ name: 'changes' }).getReader()
  assert.deepEqual((await reader.read()).value, { method: 'active', params: {} })
  await reader.cancel()
  assert.equal(streamSignal.aborted, true)
  await assert.rejects(notifications.subscribe({}), /Allow/)
  assert.equal(await notifications.requestPermission(), 'granted')
  await notifications.subscribe({ id: 'todo' })
  assert.deepEqual(await notifications.listSubscriptions(), [{ id: 'todo' }])
  await assert.rejects(notifications.unsubscribe(), /required/)
  await notifications.unsubscribe('todo')
  await notifications.unsubscribeAll()
  await disconnect()
  assert.deepEqual(calls.slice(-6), [
    ['/_pwa/register', subscription], ['/_pwa/subscribe', { id: 'todo' }], ['/_pwa/list', {}],
    ['/_pwa/unsubscribe', { id: 'todo' }], ['/_pwa/unsubscribe', {}], ['/_pwa/disconnect', {}],
  ])
  await assert.rejects(mcp.ready(), /closed/)
})

test('worker opens only same-origin notification targets', async () => {
  const handlers = {}
  const opened = []
  let notification
  const self = {
    location: new URL('https://install.test/'),
    addEventListener: (name, callback) => { handlers[name] = callback },
    registration: {
      pushManager: { getSubscription: async () => ({ endpoint: 'https://push.test/device' }) },
      showNotification: (title, options) => { notification = { title, ...options, close() {} } },
    },
    clients: { matchAll: async () => [], openWindow: url => opened.push(url) },
  }
  let payload
  const fetch = async (path, options) => ({
    ok: path === '/_pwa/delivery' && JSON.parse(options.body).endpoint === 'https://push.test/device' && !!payload,
    json: async () => payload,
  })
  runInNewContext(await readFile(join(shells, 'bridge/worker.js'), 'utf8'), { self, URL, fetch })
  let pending
  const waitUntil = promise => { pending = promise }
  const deliver = () => {
    handlers.push({ data: { json: () => ({ delivery: 'opaque', title: 'Untrusted' }) }, waitUntil })
    return pending
  }
  await deliver()
  assert.equal(notification, undefined)
  for (const url of ['/todos/abc', '//other.test', 'javascript:alert(1)', 'blob:https://install.test/id']) {
    payload = { title: 'Todo', url, icon: '//other.test/icon' }
    await deliver()
    assert.equal(notification.title, 'Todo')
    await pending
    assert.equal(notification.icon, '/_pwa/192.png')
    handlers.notificationclick({ notification, waitUntil })
    await pending
  }
  assert.deepEqual(opened, ['https://install.test/todos/abc', ...Array(3).fill('https://install.test/')])
  payload = { system: true, url: '/untrusted' }
  await deliver()
  handlers.notificationclick({ notification, waitUntil })
  await pending
  assert.equal(opened.at(-1), 'https://install.test/')
})

test('Todo builds with paired device preferences, task links and cross-shell embeds', async t => {
  const workspace = await mkdtemp(join(tmpdir(), 'todo-'))
  t.after(() => rm(workspace, { recursive: true, force: true }))
  const shellId = 'solid-v0'
  await cp(join(shells, '../examples/todo/src'), join(workspace, 'modules/root/src'), { recursive: true })
  const imports = { feedback: 'feedback', comments: 'comments' }
  const modules = { root: { shellId, entry: 'src/App.tsx', imports, exports: {} } }
  for (const name of Object.keys(imports)) {
    await cp(join(shells, `../examples/${name}/src`), join(workspace, `modules/${name}/src`), { recursive: true })
    modules[name] = { shellId: 'svelte-v0', entry: 'src/App.svelte', imports: {}, exports: { '.': 'src/index.js' } }
  }
  await writeFile(join(workspace, 'input.json'), JSON.stringify({ shellId, root: 'root', modules }))
  await promisify(execFile)(process.execPath, [compiler, workspace, shells])
  const assets = join(workspace, 'dist/assets')
  const bundle = await readFile(join(assets, (await readdir(assets)).find(file => file.endsWith('.js'))), 'utf8')
  assert.match(bundle, /new-todos/)
  assert.match(bundle, /\/todos\/\{\{recordId\}\}/)
})

async function fixture(t, shellId, source, config) {
  const workspace = await mkdtemp(join(tmpdir(), 'artifact-'))
  t.after(() => rm(workspace, { recursive: true, force: true }))
  const solid = shellId === 'solid-v0'
  const entry = solid ? 'src/Custom.tsx' : 'src/Custom.svelte'
  const modules = {
    m0: { shellId, entry, imports: { lib: 'm1', component: 'm2' }, exports: {}, config },
    m1: {
      shellId: solid ? 'svelte-v0' : 'solid-v0',
      entry: solid ? 'unused.svelte' : 'unused.tsx',
      imports: {},
      exports: { '.': 'lib.ts', lazy: 'lazy.js', component: solid ? 'unused.svelte' : 'unused.tsx' },
    },
    m2: { shellId, entry, imports: { nested: 'm1' }, exports: {} },
  }
  const files = {
    'input.json': JSON.stringify({ shellId, root: 'm0', modules }),
    [`modules/m0/${entry}`]: solid
      ? `${source}\nexport default function App() {return <h1>Custom Solid</h1>}`
      : `<script>${source}</script><h1>Custom Svelte</h1><style>h1{color:red}</style>`,
    'modules/m0/vite.config.js': 'throw Error("untrusted config")',
    'modules/m0/.env': 'VITE_SECRET=do-not-load',
    'modules/m0/src/style.css': 'body{background:blue}',
    'modules/m1/lib.ts': 'export { label } from "./inner"',
    'modules/m1/inner.ts': 'export const label: string = "static-library"',
    'modules/m1/lazy.js': 'export default "dynamic-library"',
    'modules/m1/unused.svelte': '<h2>Not shared</h2>',
    'modules/m1/unused.tsx': 'export default () => <h2>Not shared</h2>',
    [`modules/m2/${entry}`]: solid
      ? 'import { label } from "artifact:nested"; export default () => <p>Nested component {label}</p>'
      : '<script>import { label } from "artifact:nested"</script><p>Nested component {label}</p>',
  }
  for (const [path, text] of Object.entries(files)) {
    const file = join(workspace, path)
    await mkdir(dirname(file), { recursive: true })
    await writeFile(file, text)
  }
  await promisify(execFile)(process.execPath, [compiler, workspace, shells])
  return join(workspace, 'dist')
}

for (const shell of ['solid-v0', 'svelte-v0']) {
  test(`${shell}: bundles the GLB viewer through its exact shell import`, async t => {
    const dist = await fixture(t, shell, `
      import { mountGlbViewer } from "shell:geometry"
      console.log(mountGlbViewer)
    `)
    const assets = join(dist, 'assets')
    const chunks = await Promise.all((await readdir(assets)).map(file => readFile(join(assets, file), 'utf8')))
    assert.ok(chunks.some(code => code.includes('GLB assets must be self-contained.')))
  })

  test(`${shell}: bundles PDF.js and its main-thread handler lazily`, async t => {
    const dist = await fixture(t, shell, `
      import { mountPdfViewer } from "shell:pdf"
      console.log(mountPdfViewer)
    `)
    const assets = join(dist, 'assets')
    const chunks = await Promise.all((await readdir(assets)).map(file => readFile(join(assets, file), 'utf8')))
    const main = chunks.find(code => code.includes('Invalid PDF size.'))
    assert.doesNotMatch(main, /WorkerMessageHandler/)
    assert.ok(chunks.some(code => code.includes('globalThis.pdfjsWorker=') && code.includes('WorkerMessageHandler')))
  })

  test(`${shell}: resolves the editor, navigation and root config with lazy editor chunks`, async t => {
    const dist = await fixture(t, shell, `
      import { FileEditor } from "shell:editor"
      import { config } from "shell:config"
      import { navigation } from "shell:navigation"
      console.log(FileEditor, config, navigation.current())
    `, { title: 'docs-config-";throw 1;//', ['__proto__']: { enabled: true } })
    const assets = join(dist, 'assets')
    const chunks = await Promise.all((await readdir(assets)).map(file => readFile(join(assets, file), 'utf8')))
    const main = chunks.find(code => code.includes('docs-config-'))
    assert.match(main, /Loading editor/)
    assert.match(main, /__proto__/)
    assert.doesNotMatch(main, /cm-content|renderInlineAsText/)
    assert.ok(chunks.some(code => code !== main && code.includes('cm-content')))
    assert.ok(chunks.some(code => code !== main && code.includes('renderInlineAsText')))
  })

  test(`${shell}: builds fixed shell with static and dynamic imports`, async t => {
    const dist = await fixture(t, shell, `
      import "./style.css"
      import { label } from "artifact:lib"
      import Component from "artifact:component"
      import { mcp } from "shell:bridge"
      console.log(Component, label, import.meta.env.VITE_SECRET, mcp)
      import("artifact:lib/lazy").then(console.log)
    `)
    assert.match(await readFile(join(dist, 'index.html'), 'utf8'), /src="\.\/assets\//)
    const assets = join(dist, 'assets')
    const chunks = await Promise.all((await readdir(assets)).map(file => readFile(join(assets, file), 'utf8')))
    const main = chunks.find(code => code.includes('static-library'))
    assert.match(main, shell === 'solid-v0' ? /Custom Solid/ : /Custom Svelte/)
    assert.match(main, /background:blue/)
    assert.match(main, /Nested component/)
    assert.match(main, /bridge\.ready/)
    assert.doesNotMatch(main, /shell:bridge/)
    assert.doesNotMatch(main, /do-not-load|dynamic-library/)
    assert.ok(chunks.every(code => !code.includes('THREE.WebGLRenderer')))
    assert.ok(chunks.every(code => !code.includes('DotDisplay')))
    assert.ok((await readdir(assets)).every(file => !file.endsWith('.woff2')))
    assert.ok(chunks.some(code => code.includes('dynamic-library')))
  })
}

for (const [source, error] of [
  ['import "artifact:other"', /Unknown artifact import/],
  ['import("artifact:lib/private")', /Missing artifact export/],
  ['import("artifact:lib/component")', /Cross-shell imports/],
  ['import(`artifact:${location.hash}`)', /Dynamic imports require/],
  ['import "../../m1/inner.ts"', /Missing or invalid file/],
  ['import("/etc/passwd?raw")', /Unsupported import/],
  ['import "node:fs"', /Unsupported import/],
  ['import "shell:bridge/private"', /Unsupported import/],
  ['import "shell:editor/private"', /Unsupported import/],
  ['import "shell:geometry/private"', /Unsupported import/],
  ['import "shell:pdf/private"', /Unsupported import/],
  ['import "shell:controls/private"', /Unsupported import/],
  ['import "shell:dot?raw"', /Unsupported import/],
  ['import "shell:intents/private"', /Unsupported import/],
  ['import "shell:session/private"', /Unsupported import/],
  ['import "@artifacts/dot/live"', /Unsupported import/],
  ['import "pdfjs-dist"', /Unsupported import/],
  ['import "three"', /Unsupported import/],
  ['import "@artifacts/editor"', /Unsupported import/],
  ['import "svelte"', /Unsupported import/],
  ['console.log(import.meta.glob("./*"))', /import.meta.glob is unavailable/],
]) {
  test(`rejects ${source}`, t => assert.rejects(fixture(t, 'solid-v0', source), error))
}
