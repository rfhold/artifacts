import test from 'node:test'
import assert from 'node:assert/strict'
import { args, available, expand, frame, json, links, media, request, safeRead } from './src/protocol.js'
import { branches, fields, fromForm, redact, schemaFor, validate } from './src/schema.js'

test('capabilities include negotiated extensions and legacy resource subscriptions', () => {
  const legacy = { capabilities: { tools: {}, resources: { subscribe: true } } }
  assert.equal(available(legacy, 'subscriptions/listen'), true)
  for (const method of ['events/list', 'prompts/get', 'skills/list', 'unknown']) assert.equal(available(legacy, method), false)
  const modern = { capabilities: { prompts: {}, events: {}, extensions: { 'io.modelcontextprotocol/skills': {} } } }
  for (const method of ['prompts/get', 'events/stream', 'skills/list', 'skills/get']) assert.equal(available(modern, method), true)
})

test('skill manifests, files and prompts use separate per-server operations', () => {
  const capabilities = { prompts: {}, resources: {}, extensions: { 'io.modelcontextprotocol/skills': {} } }
  const info = { capabilities, effectivePermissions: { operations: [1, 6, 10, 14], skillResources: false } }
  const uri = 'skill://tasks/SKILL.md'
  assert.equal(available(info, 'skills/list'), true)
  assert.equal(available(info, 'skills/get', { uri }), false)
  assert.equal(available(info, 'resources/read', { uri }), false)
  assert.equal(available(info, 'resources/read', { uri: 'todo://tasks' }), true)
  assert.equal(available(info, 'prompts/list'), true)
  assert.equal(available(info, 'prompts/get'), false)
  info.effectivePermissions = { operations: [6, 11, 15], resourcePrefixes: ['skill://tasks/'] }
  assert.equal(available(info, 'skills/list'), false)
  assert.equal(available(info, 'skills/get', { uri }), true)
  assert.equal(available(info, 'skills/get', { uri: 'skill://other/SKILL.md' }), false)
  assert.equal(available(info, 'resources/read', { uri }), true)
  assert.equal(available(info, 'prompts/get'), true)
})

test('explicit grants can further restrict advertised capabilities', () => {
  const info = { capabilities: { tools: {}, resources: {} },
    effectivePermissions: { operations: [2, 3, 'resources/read'], tools: ['find'], resourcePrefixes: ['demo://catalog/'] } }
  assert.equal(available(info, 'tools/list'), true)
  assert.equal(available(info, 'tools/call', { name: 'delete' }), false)
  assert.equal(available(info, 'tools/call', { name: 'find' }), true)
  assert.equal(available(info, 'resources/list'), false)
  assert.equal(available(info, 'resources/read', { uri: 'demo://private' }), false)
  assert.equal(available(info, 'resources/read', { uri: 'demo://catalog/1' }), true)
  assert.equal(available({ permissions: { operations: [] } }, 'tools/list'), false)
  const scoped = { permissions: { resourcePrefixes: ['=demo://item'], constraints: ['{}'] } }
  assert.equal(available(scoped, 'resources/read', { uri: 'demo://item' }), true)
  assert.equal(available(scoped, 'resources/read', { uri: 'demo://item2' }), false)
  assert.equal(available(scoped, 'subscriptions/listen', { notifications: { resourceSubscriptions: ['demo://item2'] } }), false)
})

test('only known read methods may be replayed, even when a tool claims to be safe', () => {
  for (const method of ['tools/call', 'events/stream', 'subscriptions/listen', 'notifications/events/event', 'new/read']) assert.equal(safeRead(method), false)
  for (const method of ['ping', 'tools/list', 'resources/read', 'skills/get', 'prompts/get']) assert.equal(safeRead(method), true)
})

test('bridge denial, lost tool acknowledgement and tool error remain distinct', async () => {
  const invoke = async server => request(server, 'tools/call', { name: 'run' }, new AbortController().signal)
  const failure = message => ({ request: async () => { throw Error(message) } })
  assert.equal((await invoke(failure('BINDING_DENIED'))).status, 'Denied')
  assert.equal((await invoke(failure('timeout'))).status, 'Outcome unknown')
  assert.equal((await invoke(failure('Artifact launch closed'))).status, 'Outcome unknown')
  assert.equal((await request(failure('LAUNCH_EXPIRED'), 'ping', {}, new AbortController().signal)).status, 'Denied')
  assert.equal((await invoke(failure('AbortError'))).status, 'Outcome unknown')
  assert.equal((await invoke({ request: async () => ({ isError: true }) })).status, 'Error')
})

test('event timing, reconnect, truncation and opaque cursors are preserved', () => {
  const message = { method: 'notifications/events/active', params: { cursor: 'opaque', truncated: true } }
  const entry = frame(message, performance.now() - 50)
  assert.equal(entry.cursor, 'opaque')
  assert.equal(entry.status, 'Truncated')
  assert.ok(entry.ms >= 49)
  assert.equal(frame({ ...message, params: {} }, 0, true).status, 'Reconnected')
})

test('templates expand typed fields and prompt arguments preserve required names', () => {
  const template = 'demo://catalog/{id}{?count,enabled}'
  const schema = schemaFor('Templates', { uriTemplate: template, inputSchema: { properties: {
    count: { type: 'integer' }, enabled: { type: 'boolean' }
  } } })
  assert.deepEqual(schema.required, ['id'])
  const values = validate(schema, { id: 'a/b', count: 0, enabled: false })
  assert.equal(expand(template, new Map(Object.entries(values))), 'demo://catalog/a%2Fb?count=0&enabled=false')
  assert.equal(expand('demo://list{?tags*,options*}', new Map([['tags', ['a', 'b c']], ['options', { id: 0 }]])),
    'demo://list?tags=a&tags=b%20c&id=0')
  const prompt = schemaFor('Prompts', { arguments: [{ name: 'day', required: true }] })
  assert.throws(() => validate(prompt, {}), /Missing day/)
  assert.throws(() => validate(prompt, { day: 1 }), /Invalid day/)
})

test('provider oneOf action inputs select nested allOf fields; blanks omit secrets and undeclared keys', () => {
  const schema = { oneOf: [
    { properties: { action: { const: 'catalog.read' } }, required: ['action'] },
    { properties: { action: { const: 'item.update' }, input: { allOf: [
      { type: 'object', properties: { id: { type: 'integer' }, tags: { type: 'array' }, value: { type: 'string' } }, required: ['id'] },
      { not: { type: 'null' } }
    ] } }, required: ['action', 'input'] }
  ] }
  assert.equal(branches(schema).length, 2)
  assert.throws(() => validate(schema, { action: 'other' }), /advertised/)
  assert.throws(() => validate(schema, { action: 'item.update' }), /Missing input.id/)
  assert.deepEqual(fields(schema, 'catalog.read'), [])
  const values = fromForm(new Map([['0', '9007199254740993'], ['1', '["private"]'], ['2', 'secret']]),
    fields(schema, 'item.update'), { action: 'item.update', unknown: 'token' })
  assert.equal(values.input.id, 9007199254740993n)
  assert.deepEqual(args(json(values)), values)
  assert.deepEqual(redact(schema, values), { action: 'item.update', input: { id: null, tags: null, value: null } })
})

test('untrusted keys stay own properties, including in templates', () => {
  const schema = args('{"properties":{"__proto__":{"properties":{"secret":{"type":"string"}}}},"required":["__proto__"]}')
  const values = fromForm(new Map([['0', 'value']]), fields(schema), {})
  assert.equal(values.__proto__.secret, 'value')
  assert.equal({}.secret, undefined)
  assert.equal(json(redact(schema, values)).includes('value'), false)
})

test('resource links include JSON text and skill manifests; previews only accept embedded raster/audio data', () => {
  const data = { skill: { resources: [{ uri: 'skill://example/references/manual.md' }] }, contents: [
    { text: '{"resource_uri":"demo://catalog"}' }, { blob: 'YQ==', mimeType: 'image/png' },
    { blob: 'YQ==', mimeType: 'image/svg+xml' }, { blob: 'https://example.invalid', mimeType: 'image/png' }
  ] }
  assert.deepEqual(links(data), ['skill://example/references/manual.md', 'demo://catalog', 'https://example.invalid'])
  assert.equal(media(data).length, 1)
  assert.equal(media(data)[0].src, 'data:image/png;base64,YQ==')
})
