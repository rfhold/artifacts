import { readdir, readFile } from 'node:fs/promises'
import { relative, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createHash } from 'node:crypto'
import { isDeepStrictEqual } from 'node:util'
import { createClient } from '@connectrpc/connect'
import { createGrpcWebTransport } from '@connectrpc/connect-web'
import { ArtifactService, BridgeOperation } from './src/gen/artifacts/v1/artifact_pb.ts'
import { BuildService } from './src/gen/artifacts/v1/build_pb.ts'
import { DocumentKind, StorageService } from './src/gen/artifacts/v1/storage_pb.ts'
import { StoreService } from './src/gen/artifacts/v1/store_pb.ts'

const cookie = process.env.ARTIFACTS_COOKIE?.trim()
if (!cookie) throw Error('Set ARTIFACTS_COOKIE to the signed-in localhost session cookie (name=value).')
const reviewer = process.env.ARTIFACTS_FEEDBACK_REVIEWER?.trim()
if (['public', 'authenticated'].includes(reviewer)) throw Error('Expected an individual reviewer user ID')
const publicFeedback = process.argv.includes('--public-feedback')
function port(name, fallback) {
  const value = process.env[name] ?? String(fallback)
  if (!/^[1-9]\d{0,4}$/.test(value) || Number(value) > 65535) throw Error(`Invalid ${name}`)
  return value
}
const baseUrl = new URL(`http://localhost:${port('ARTIFACTS_PORT', 8080)}`).origin
const runtimePort = port('ARTIFACTS_RUNTIME_PORT', 8081)
function authenticatedFetch(url, init = {}) {
  if (new URL(url).origin !== baseUrl) throw Error('Unexpected configuration origin')
  const headers = new Headers(init.headers)
  headers.set('Cookie', cookie)
  headers.set('Origin', baseUrl)
  return fetch(url, { ...init, headers, redirect: 'error' })
}
async function configure(kind, id, patch) {
  const url = `${baseUrl}/access/${kind}/${id}`
  const current = await authenticatedFetch(url)
  if (!current.ok) throw Error(`GET ${url}: ${current.status}`)
  const { acl, revision } = await current.json()
  const saved = await authenticatedFetch(url, {
    method: 'PUT', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ acl: { ...acl, ...patch }, revision }),
  })
  if (!saved.ok) throw Error(`PUT ${url}: ${saved.status}`)
}
const transport = createGrpcWebTransport({ baseUrl, fetch: authenticatedFetch })
const builds = createClient(BuildService, transport)
const artifacts = createClient(ArtifactService, transport)
const storage = createClient(StorageService, transport)
const stores = createClient(StoreService, transport)
if (!(await artifacts.listShells({})).shells.some(s => s.id === 'mcp-v1')) {
  throw Error('Todo requires ARTIFACTS_ENDPOINTS=1 and the runtime sidecars on both services. Use the current Compose stack.')
}
const { origins } = await builds.listOrigins({})
const storeList = []
let cursor = ''
do {
  const page = await stores.listStores({ cursor })
  storeList.push(...page.stores)
  cursor = page.nextCursor
} while (cursor)
const all = Object.values(BridgeOperation).filter(n => typeof n === 'number' && n > 0)
const isolated = process.argv.includes('--composition')
const prefix = isolated ? 'composition' : 'example'
const label = isolated ? 'Composition' : 'Example'
const pins = {}
const upgrade = process.argv.includes('--upgrade-todo')
if (publicFeedback && !isolated) throw Error('Use --public-feedback only with fresh --composition examples')
if (isolated && upgrade) throw Error('Use --upgrade-todo only with the original examples')
if (upgrade && process.argv.includes('--docs-only')) throw Error('Choose one example command')
const originFor = slug => `http://${prefix}-${slug}.localhost:${runtimePort}`
const { documents: installed } = await storage.listDocuments({ kind: DocumentKind.ARTIFACT })
const assigned = slug => installed.find(d => d.id === origins.find(o => o.origin === originFor(slug))?.artifactId)
const storeNamed = name => storeList.find(s => s.spec.name === name)
const originalTodo = upgrade && assigned('todo')
if (upgrade) {
  if (!originalTodo) throw Error('Original Todo not installed')
  const body = JSON.parse(originalTodo.json)
  const original = body.versions[0]
  const hashes = ['0907d116e051c28745000a6658d2b7e25db7d748f8fdd27028c3684ab5a2b3dc', '2b57e9eb6f2a3af2e58b7f352f3ddd12ae3165838ebbb00b4082b54c6727ad0d']
  const retained = storeNamed('Example Todo')
  const grant = original.bindings?.[0]
  if (!retained || body.promoted !== 1 || body.versions.length !== 1 || original.files.length !== 2 ||
      original.files.some((f, i) => f.data.sha256 !== hashes[i]) || original.title !== 'Todo' ||
      original.entry !== 'src/App.tsx' || original.shellId !== 'solid-v0' || original.bindings?.length !== 1 ||
      original.imports || original.exports || original.pwa || grant.connectionId !== 'artifacts' ||
      grant.alias !== 'artifacts' || !isDeepStrictEqual(grant.resourcePrefixes, [`artifacts://stores/${retained.id}/`]) ||
      !isDeepStrictEqual(grant.tools, ['list_stores', 'find_records', 'write_batch']) ||
      !isDeepStrictEqual(grant.operations, [BridgeOperation.DISCOVER, BridgeOperation.LIST_TOOLS, BridgeOperation.CALL_TOOL, BridgeOperation.LISTEN]))
    throw Error('Todo has changed; refusing to upgrade')
}
const examples = [
  ['feedback', 'Feedback', 'svelte-v0'],
  ['comments', 'Comments', 'svelte-v0'],
  ['inspector', 'MCP Inspector', 'svelte-v0'],
  ['todo', 'Todo', 'solid-v0', 'todos', { title: 'string', completed: 'boolean' }],
  ['blog', 'Blog', 'svelte-v0', 'posts', { title: 'string', body: 'string' }],
  ['docs', 'Docs', 'svelte-v0'],
]

const purposes = {
  feedback: 'Read feedback and page snapshots, and save review status and notes.',
  comments: 'Review comment threads, reply and manage their resolution.',
  inspector: 'Explore available tools and resources, run tool calls and inspect responses and events.',
  todo: 'Read and edit tasks and receive task changes.',
  blog: 'Read, write and delete blog posts.',
  docs: 'Browse, edit, move and delete documentation files and receive file changes.',
}
function accessFor(slug, imports) {
  const access = { purposes: { artifacts: purposes[slug] }, publicAccess: [] }
  if (slug === 'todo') access.purposes.todo = 'Use the task server for revision-checked changes to your Todo list.'
  if (imports?.comments) {
    access.purposes['dep.comments.conversations'] = 'Read and start comment threads on this page, reply and manage their resolution.'
  }
  if (imports?.feedback) {
    access.purposes['dep.feedback.submissions'] = 'Send your feedback message and page details to reviewers.'
    access.purposes['dep.feedback.snapshots'] = 'Attach a snapshot of this page to your feedback.'
    if (publicFeedback) access.publicAccess.push('dep.feedback.submissions', 'dep.feedback.snapshots')
  }
  return access
}

async function sources(root) {
  const files = []
  for (const dir of ['assets/', 'src/']) {
    for (const file of await readdir(new URL(dir, root), { recursive: true, withFileTypes: true })) {
      if (!file.isFile()) continue
      const path = relative(fileURLToPath(root), join(file.parentPath, file.name))
      files.push({ path, data: await readFile(new URL(path, root)) })
    }
  }
  return files
}

for (const slug of ['comments', 'feedback']) {
  const doc = assigned(slug)
  if (!doc) continue
  const root = new URL(`../examples/${slug}/`, import.meta.url)
  const { requirements } = JSON.parse(await readFile(new URL('stores.json', root), 'utf8'))
  const body = JSON.parse(doc.json)
  const v = body.versions[body.promoted - 1]
  const title = examples.find(([id]) => id === slug)[1]
  const bindings = {}
  for (const slot of Object.keys(requirements)) {
    const store = storeNamed(`${label} ${title} · ${slot}`)
    if (!store) throw Error(`Missing example store: ${title} · ${slot}`)
    bindings[slot] = store.id
  }
  const files = await sources(root)
  if (v?.title !== title || v.shellId !== 'svelte-v0' || v.entry !== 'src/App.svelte' ||
      !isDeepStrictEqual(v.requirements, requirements) || !isDeepStrictEqual(v.config?.stores, bindings) ||
      !isDeepStrictEqual(v.access, accessFor(slug)) ||
      !isDeepStrictEqual(v.exports, { '.': 'src/index.js' }) || Object.keys(v.imports ?? {}).length ||
      v.files.length !== files.length || files.some(({ path, data }) =>
        v.files.find(f => f.path === path)?.data.sha256 !== createHash('sha256').update(data).digest('hex')))
    throw Error(`The library at ${originFor(slug)} differs from the example. Review it before import.`)
  pins[slug] = { artifactId: doc.id, version: body.promoted, requirements, bindings }
}

for (const [slug, title, shellId, collection, fields] of examples) {
  const library = ['feedback', 'comments'].includes(slug)
  if (isolated && slug === 'inspector') continue
  if (!library && process.argv.includes('--docs-only') && slug !== 'docs') continue
  const url = originFor(slug)
  const existing = origins.find(o => o.origin === url)
  if (upgrade && !library && slug !== 'todo') continue
  if (existing?.artifactId && !(upgrade && slug === 'todo')) {
    if (library && !pins[slug]) throw Error(`Unverified library at ${url}`)
    console.log(`Already assigned: ${url}. Skipped. ${baseUrl}/launch/${existing.artifactId}`)
    continue
  }
  const root = new URL(`../examples/${slug}/`, import.meta.url)
  const files = []
  for (const { path, data } of await sources(root)) {
    const { sha256 } = await storage.putBlob({ data })
    files.push({ path, data: { sha256, type: 'text/plain' } })
  }
  const binding = { alias: 'artifacts', connectionId: 'artifacts', operations: all }
  const previous = upgrade && slug === 'todo' ? originalTodo : undefined
  const body = previous ? JSON.parse(previous.json) : { versions: [] }
  let config, requirements
  if (library) {
    const manifest = JSON.parse(await readFile(new URL('stores.json', root), 'utf8'))
    requirements = manifest.requirements
    config = { stores: {} }
    binding.operations = [BridgeOperation.CALL_TOOL]
    binding.tools = ['find_records', 'write_batch']
    binding.resourcePrefixes = []
    for (const [slot, spec] of Object.entries(requirements)) {
      const name = `${label} ${title} · ${slot}`
      if (storeNamed(name)) throw Error(`Store "${name}" already exists`)
      const policy = manifest.policies?.[slot]
      if (!policy) throw Error(`Missing store policy for ${name}`)
      if (!publicFeedback) delete policy.assignments.public
      if (slug === 'feedback' && reviewer) policy.assignments[reviewer] = ['reviewer']
      const kind = { case: spec.kind, value: {} }
      if (spec.kind === 'objects') binding.tools.push('read_object')
      else {
        kind.value.collections = Object.entries(manifest.schemas[slot]).map(([name, fields]) => ({
          name, schemaJson: JSON.stringify({
            type: 'object', required: Object.keys(fields), additionalProperties: false,
            properties: Object.fromEntries(Object.entries(fields).map(([field, type]) => [field, { type }])),
          }),
        }))
      }
      const { store } = await stores.createStore({ spec: { name, kind } })
      await configure('store', store.id, policy)
      config.stores[slot] = store.id
      binding.resourcePrefixes.push(`artifacts://stores/${store.id}/`)
    }
  } else if (slug === 'docs') {
    const name = `${label} Docs`
    if (storeNamed(name)) {
      throw new Error(`Store "${name}" already exists; refusing to reuse it.`)
    }
    const { store } = await stores.createStore({ spec: { name, kind: { case: 'objects', value: {} } } })
    config = { title: 'Docs', storeId: store.id, root: '', home: 'README.md', editable: true }
    binding.operations = [BridgeOperation.DISCOVER, BridgeOperation.LIST_TOOLS, BridgeOperation.CALL_TOOL,
      BridgeOperation.LISTEN, BridgeOperation.LIST_EVENTS, BridgeOperation.STREAM_EVENTS]
    binding.tools = ['list_objects', 'read_object', 'put_object', 'move_object', 'delete_object']
    binding.resourcePrefixes = [`artifacts://stores/${store.id}/`]
    const content = new URL('content/', root)
    for (const file of await readdir(content, { recursive: true, withFileTypes: true })) {
      if (!file.isFile()) continue
      const key = relative(fileURLToPath(content), join(file.parentPath, file.name))
      await stores.putObject({
        key: { storeId: store.id, key }, data: await readFile(new URL(key, content)),
        contentType: key.endsWith('.md') ? 'text/markdown' : 'application/json',
      })
    }
  } else if (collection) {
    const name = `${label} ${title}`
    config = { storeName: name }
    const retained = storeNamed(name)
    if (!upgrade && retained) {
      throw new Error(`Store "${name}" already exists; refusing to reuse it.`)
    }
    const schemaJson = JSON.stringify({
      type: 'object', required: Object.keys(fields), additionalProperties: false,
      properties: Object.fromEntries(Object.entries(fields).map(([k, type]) => [k, { type }])),
    })
    const { store } = upgrade ? { store: retained } : await stores.createStore({
      spec: { name, kind: { case: 'relational', value: { collections: [{ name: collection, schemaJson }] } } },
    })
    binding.operations = [BridgeOperation.DISCOVER, BridgeOperation.LIST_TOOLS, BridgeOperation.CALL_TOOL, BridgeOperation.LISTEN]
    binding.tools = ['list_stores', 'find_records', 'write_batch']
    binding.resourcePrefixes = [`artifacts://stores/${store.id}/`]
    if (slug === 'todo') {
      binding.operations.push(BridgeOperation.LIST_EVENTS, BridgeOperation.STREAM_EVENTS)
      binding.tools.push('get_record')
      config.storeId = store.id
      const manifest = JSON.parse(await readFile(new URL('artifact.json', root), 'utf8'))
      manifest.stores.tasks.id = store.id
      const upload = async (path, data) => {
        const { sha256 } = await storage.putBlob({ data })
        files.push({ path, data: { sha256, type: 'text/plain' } })
      }
      await upload('artifact.json', Buffer.from(JSON.stringify(manifest)))
      for (const dir of ['server/', 'skills/']) {
        for (const file of await readdir(new URL(dir, root), { recursive: true, withFileTypes: true })) {
          if (!file.isFile()) continue
          const path = relative(fileURLToPath(root), join(file.parentPath, file.name))
          await upload(path, await readFile(new URL(path, root)))
        }
      }
    }
  }
  const origin = existing ?? (await builds.saveOrigin({ origin: url })).origin
  const id = previous?.id ?? crypto.randomUUID()
  const entry = shellId === 'solid-v0' ? 'src/App.tsx' : 'src/App.svelte'
  const version = { title, shellId, entry, files, saved: Date.now(), bindings: [binding], config }
  if (slug === 'todo') version.bindings.push({ alias: 'todo', connectionId: 'self',
    operations: [BridgeOperation.CALL_TOOL], tools: ['create_task', 'list_tasks', 'get_task', 'update_task', 'complete_task', 'delete_task'] })
  if (library) {
    version.requirements = requirements
    version.exports = { '.': 'src/index.js' }
    pins[slug] = { artifactId: id, version: 1, requirements, bindings: config.stores }
  } else version.imports = slug === 'inspector' ? { feedback: pins.feedback } : pins
  version.access = accessFor(slug, version.imports)
  version.appearance = { icon: 'assets/icon.svg', themeColor: '#000000', backgroundColor: '#000000' }
  if (slug === 'todo') version.pwa = { enabled: true, name: title, display: 'standalone' }
  body.versions.push(version)
  const { revision } = await storage.writeDocument({
    kind: DocumentKind.ARTIFACT, id, expectedRevision: previous?.revision, json: JSON.stringify({ ...body, originId: origin.id }),
  })
  if (slug === 'feedback' && reviewer) await configure('artifact', id, { members: { [reviewer]: 'viewer' } })
  if (publicFeedback && version.imports?.feedback) await configure('artifact', id, { public: true })
  const { build } = await artifacts.promoteArtifactVersion({ id, versionId: String(body.versions.length), expectedRevision: String(revision) })
  for await (const { build: current } of builds.watchBuild({ id: build.id }, { timeoutMs: 120000 })) {
    if (current.status === 'failed' || current.status === 'cancelled') throw new Error(`${title}: ${current.error}`)
    if (current.status === 'succeeded') break
  }
  console.log(`${title}: ${url} · ${baseUrl}/launch/${id}`)
}
