import { readdir, readFile } from 'node:fs/promises'
import { relative, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createClient } from '@connectrpc/connect'
import { createGrpcWebTransport } from '@connectrpc/connect-web'
import { ArtifactService, BridgeOperation } from './src/gen/artifacts/v1/artifact_pb.ts'
import { BuildService } from './src/gen/artifacts/v1/build_pb.ts'
import { DocumentKind, StorageService } from './src/gen/artifacts/v1/storage_pb.ts'
import { StoreService } from './src/gen/artifacts/v1/store_pb.ts'

const baseUrl = `http://localhost:${process.env.ARTIFACTS_PORT ?? 8080}`
const transport = createGrpcWebTransport({ baseUrl })
const builds = createClient(BuildService, transport)
const artifacts = createClient(ArtifactService, transport)
const storage = createClient(StorageService, transport)
const stores = createClient(StoreService, transport)
const { origins } = await builds.listOrigins({})
const { documents } = await storage.listDocuments({ kind: DocumentKind.STORE })
const all = Object.values(BridgeOperation).filter(n => typeof n === 'number' && n > 0)
const examples = [
  ['inspector', 'MCP Inspector', 'svelte-v0'],
  ['todo', 'Todo', 'solid-v0', 'todos', { title: 'string', completed: 'boolean' }],
  ['blog', 'Blog', 'svelte-v0', 'posts', { title: 'string', body: 'string' }],
  ['docs', 'Docs', 'svelte-v0'],
]

for (const [slug, title, shellId, collection, fields] of examples) {
  if (process.argv.includes('--docs-only') && slug !== 'docs') continue
  const url = `http://example-${slug}.localhost:${process.env.ARTIFACTS_RUNTIME_PORT ?? 8081}`
  const existing = origins.find(o => o.origin === url)
  const upgrade = process.argv.includes('--upgrade-todo')
  if (upgrade && slug !== 'todo') continue
  if (existing?.artifactId && !upgrade) {
    console.log(`Already assigned: ${url}. Skipped. ${baseUrl}/launch/${existing.artifactId}`)
    continue
  }
  const root = new URL(`../examples/${slug}/`, import.meta.url)
  const files = []
  for (const file of await readdir(new URL('src/', root), { recursive: true, withFileTypes: true })) {
    if (!file.isFile()) continue
    const path = relative(fileURLToPath(root), join(file.parentPath, file.name))
    const data = await readFile(new URL(path, root))
    const { sha256 } = await storage.putBlob({ data })
    files.push({ path, data: { sha256, type: 'text/plain' } })
  }
  const binding = { alias: 'artifacts', connectionId: 'artifacts', operations: all }
  let previous
  let body = { versions: [] }
  if (upgrade) {
    const rows = await storage.listDocuments({ kind: DocumentKind.ARTIFACT })
    previous = rows.documents.find(d => d.id === existing?.artifactId)
    if (!previous) throw Error('Original Todo not installed')
    body = JSON.parse(previous.json)
    const original = body.versions[0]
    const hashes = ['0907d116e051c28745000a6658d2b7e25db7d748f8fdd27028c3684ab5a2b3dc', '2b57e9eb6f2a3af2e58b7f352f3ddd12ae3165838ebbb00b4082b54c6727ad0d']
    if (body.promoted !== 1 || body.versions.length !== 1 || original.files.length !== 2 ||
        original.files.some((f, i) => f.data.sha256 !== hashes[i]) || original.title !== title ||
        original.entry !== 'src/App.tsx' || original.shellId !== shellId || original.bindings.length !== 1 ||
        original.bindings[0].connectionId !== 'artifacts' || original.imports || original.exports || original.pwa)
      throw Error('Todo has changed; refusing to upgrade')
  }
  let config
  if (slug === 'docs') {
    const name = 'Example Docs'
    if (documents.some(d => JSON.parse(d.json).name === name)) {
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
    const name = `Example ${title}`
    const retained = documents.find(d => JSON.parse(d.json).name === name)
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
    if (upgrade) {
      const b = body.versions[0].bindings[0]
      if (Object.keys(binding).some(k => JSON.stringify(b[k]) !== JSON.stringify(binding[k]))) throw Error('Todo bindings changed')
    }
    if (slug === 'todo') binding.operations.push(BridgeOperation.LIST_EVENTS, BridgeOperation.STREAM_EVENTS)
  }
  const origin = existing ?? (await builds.saveOrigin({ origin: url })).origin
  const id = previous?.id ?? crypto.randomUUID()
  const entry = shellId === 'solid-v0' ? 'src/App.tsx' : 'src/App.svelte'
  const version = { title, shellId, entry, files, saved: Date.now(), bindings: [binding], config }
  if (slug === 'todo') version.pwa = { enabled: true, name: title, themeColor: '#162235', display: 'standalone' }
  body.versions.push(version)
  const { revision } = await storage.writeDocument({
    kind: DocumentKind.ARTIFACT, id, expectedRevision: previous?.revision, json: JSON.stringify({ ...body, originId: origin.id }),
  })
  const { build } = await artifacts.promoteArtifactVersion({ id, versionId: String(body.versions.length), expectedRevision: String(revision) })
  for await (const { build: current } of builds.watchBuild({ id: build.id }, { timeoutMs: 120000 })) {
    if (current.status === 'failed' || current.status === 'cancelled') throw new Error(`${title}: ${current.error}`)
    if (current.status === 'succeeded') break
  }
  console.log(`${title}: ${baseUrl}/launch/${id}`)
}
