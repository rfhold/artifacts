import assert from 'node:assert/strict'
import test from 'node:test'
import { tsImport } from 'tsx/esm/api'

const { addServer, canAddServer, endpointBinding, endpointUrl, privateSource, reviewManifest, sourceGroups, uuidPattern } =
  await tsImport('./endpoints.ts', import.meta.url)

test('Add server preserves the UI version and creates a private ABI 1 tool without grants', async () => {
  const version = { entry: 'src/App.svelte', files: [{ path: 'src/App.svelte', data: 'Hello' }] }
  const next = addServer(version)
  assert.equal(version.files.length, 1)
  assert.equal(next.entry, version.entry)
  assert.deepEqual(next.files.filter(f => !privateSource(f.path)), version.files)
  assert.equal(next.bindings, undefined)
  const [, manifest, handler] = next.files
  assert.equal(manifest.path, 'artifact.json')
  assert.equal(handler.path, 'server/hello.js')
  assert.equal(JSON.parse(manifest.data).tools[0].handler, handler.path)
  assert.deepEqual(reviewManifest(manifest.data), { external: false, summary: 'tools: hello' })
  const { default: hello } = await import(`data:text/javascript,${encodeURIComponent(handler.data)}`)
  assert.deepEqual(await hello({}, { name: 'Ada' }), { message: 'Hello, Ada!' })
  assert.throws(() => addServer(next))
})

test('private source stays separate from similarly named browser paths', () => {
  for (const path of ['artifact.json', 'server/hello.js', 'server/other.js', 'skills/tasks/SKILL.md']) {
    assert.equal(privateSource(path), true)
    assert.equal(canAddServer({ files: [{ path }] }), false)
  }
  for (const path of ['src/artifact.json', 'servers/hello.js', 'src/server/index.ts', 'skills.js']) {
    assert.equal(privateSource(path), false)
  }
})

test('legacy browser paths stay available until artifact.json declares an endpoint', () => {
  const files = [{ path: 'src/app.js' }, { path: 'server/data.js' }, { path: 'skills/help.md' }]
  assert.deepEqual(sourceGroups(files).appFiles, files)
  assert.deepEqual(sourceGroups(files).serverFiles, [])
  const manifest = { path: 'artifact.json' }
  const groups = sourceGroups([...files, manifest])
  assert.deepEqual(groups.appFiles, files.slice(0, 1))
  assert.deepEqual(groups.serverFiles, [...files.slice(1), manifest])
})

test('external access requires a literal boolean and uses the platform origin', t => {
  assert.equal(reviewManifest('{"abi":1}').external, false)
  assert.equal(reviewManifest('{"abi":1,"external":true}').external, true)
  assert.throws(() => reviewManifest('{"abi":1,"external":"true"}'))
  assert.throws(() => reviewManifest('{"abi":2,"external":true}'))
  globalThis.location = new URL('https://platform.test:8443/artifacts/new')
  t.after(() => { delete globalThis.location })
  const id = '00000000-0000-4000-8000-000000000abc'
  assert.equal(endpointUrl(id), `https://platform.test:8443/mcp/${id}`)
  assert.equal(endpointBinding('self'), true)
  assert.equal(endpointBinding(`endpoint:${id}`), true)
  assert.equal(endpointBinding(id), false)
  assert.equal(endpointBinding('artifacts'), false)
  const uuid = new RegExp(`^${uuidPattern}$`)
  assert.match(id, uuid)
  for (const invalid of [id.toUpperCase(), id.replaceAll('-', ''), `endpoint:${id}`, `${id}/`]) {
    assert.doesNotMatch(invalid, uuid)
  }
})
