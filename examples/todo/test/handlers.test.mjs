import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import test from 'node:test'
import manifest from '../artifact.json' with { type: 'json' }

const handlers = new Map()
for (const entry of [...manifest.tools, ...manifest.resources, ...manifest.prompts]) {
  const { default: handler } = await import(`../${entry.handler}`)
  handlers.set(entry.uri ?? entry.name, handler)
}

function fixture() {
  const rows = new Map()
  const events = []
  let revision = 0
  function put({ id, fields }) {
    assert.deepEqual(Object.keys(fields).sort(), ['completed', 'title'])
    const row = { id, fields, revision: String(++revision) }
    rows.set(id, row)
    return row
  }
  const store = {
    async create(row) {
      if (rows.has(row.id)) throw Error('Already exists')
      return put(row)
    },
    async get(id) {
      if (!rows.has(id)) throw Error('Unavailable')
      return rows.get(id)
    },
    async update(row) {
      if (rows.get(row.id)?.revision !== row.revision) throw Error('Conflict')
      return put(row)
    },
    async delete({ id, revision }) {
      if (rows.get(id)?.revision !== revision) throw Error('Conflict')
      rows.delete(id)
      return {}
    },
    async find({ cursor }) {
      const index = cursor ? Number(cursor) : 0
      return { records: [...rows.values()].slice(index, index + 1), nextCursor: rows.size > index + 1 ? String(index + 1) : null }
    },
  }
  const ctx = {
    store(alias) { assert.equal(alias, 'tasks'); return store },
    events: { async emit(name, data) {
      assert.equal(rows.get(data.taskId)?.fields.completed, true)
      events.push({ name, data })
    } },
  }
  return { rows, events, store, call: (name, input = {}) => handlers.get(name)(ctx, input) }
}
const input = { title: '  Shop  ', idempotencyKey: 'one' }

test('manifest declares accessible tools, resource handlers, prompt and skill references', async () => {
  assert.equal(manifest.abi, 1)
  assert.equal(manifest.stores.tasks.alias, 'artifacts')
  assert.equal(manifest.stores.tasks.collection, 'todos')
  assert.equal(handlers.get('get_task'), handlers.get('todo://tasks/{id}'))
  assert.equal(handlers.get('list_tasks'), handlers.get('todo://tasks'))
  const path = new URL(`../${manifest.skills[0].path}`, import.meta.url)
  const skill = await readFile(path, 'utf8')
  assert.ok(skill.includes('](references/reminders.md)'))
  assert.match(await readFile(new URL('references/reminders.md', path), 'utf8'), /new occurrence of a finished task/)
})

test('create retries return the committed task and preserve later edits', async () => {
  const { call, rows } = fixture()
  const original = await call('create_task', input)
  assert.deepEqual(original.fields, { title: 'Shop', completed: false })
  assert.deepEqual(await call('create_task', input), original)
  const edited = await call('update_task', { id: original.id, expectedRevision: original.revision, title: 'Order' })
  await assert.rejects(call('create_task', input), /Already exists/)
  assert.deepEqual(await call('todo://tasks/{id}', { id: original.id }), edited)
  assert.equal(rows.size, 1)
})

test('completion uses the original ID, checks the revision, emits once after commit and supports explicit undo', async () => {
  const { call, events, store } = fixture()
  const existing = await store.create({ id: 'legacy', fields: { title: 'Original', completed: false } })
  const ref = { id: existing.id, expectedRevision: existing.revision }
  const done = await call('complete_task', ref)
  assert.deepEqual(done.fields, { title: 'Original', completed: true })
  await assert.rejects(call('complete_task', ref), /changed/)
  await assert.rejects(call('update_task', { ...ref, title: 'stale' }), /changed/)
  await assert.rejects(call('delete_task', ref), /Conflict/)
  const current = { id: ref.id, expectedRevision: done.revision }
  assert.deepEqual(await call('complete_task', current), done)
  assert.deepEqual(events, [{ name: 'task.completed', data: { taskId: 'legacy' } }])
  const open = await call('update_task', { ...current, reopen: true })
  assert.equal(open.fields.completed, false)
  assert.deepEqual(await call('delete_task', { id: open.id, expectedRevision: open.revision }), {})
  await assert.rejects(call('get_task', { id: open.id }), /Unavailable/)
})

test('a conflict or removed collaborator cannot emit a completion event', async () => {
  const { call, store, events } = fixture()
  const { id, revision: expectedRevision } = await call('create_task', input)
  store.update = async () => { throw Error('Conflict') }
  await assert.rejects(call('complete_task', { id, expectedRevision }), /Conflict/)
  store.get = async () => { throw Error('Denied') }
  await assert.rejects(call('complete_task', { id, expectedRevision }), /Denied/)
  await assert.rejects(call('todo://tasks/{id}', { id }), /Denied/)
  assert.deepEqual(events, [])
})

test('filtered pages preserve cursors, and the prompt excludes completed tasks', async () => {
  const { call } = fixture()
  const { id, revision: expectedRevision } = await call('create_task', input)
  await call('complete_task', { id, expectedRevision })
  const second = await call('create_task', { ...input, idempotencyKey: 'two', title: 'Walk' })
  assert.deepEqual(await call('list_tasks', { completed: false }), { records: [], nextCursor: '1' })
  assert.deepEqual(await call('list_tasks', { completed: false, cursor: '1' }), { records: [second], nextCursor: '' })
  assert.equal((await call('todo://tasks')).records[0].id, id)
  const { messages: [{ role, content }] } = await call('plan_my_day')
  assert.equal(role, 'user')
  assert.match(content.text, /partial list/)
  assert.doesNotMatch(content.text, /Shop/)
  await call('delete_task', { id, expectedRevision: (await call('get_task', { id })).revision })
  assert.match((await call('plan_my_day')).messages[0].content.text, /Walk/)
})

test('bad inputs fail before any task write', async () => {
  const { call, rows } = fixture()
  for (const title of [undefined, false, ' ', 'a'.repeat(201)]) {
    await assert.rejects(call('create_task', { ...input, title }))
  }
  for (const idempotencyKey of ['', 'a/b', '..', 'a'.repeat(97), 1]) {
    await assert.rejects(call('create_task', { ...input, idempotencyKey }))
  }
  for (const name of ['delete_task', 'update_task', 'complete_task']) await assert.rejects(call(name, { id: 'a' }))
  await assert.rejects(call('list_tasks', { completed: 'yes' }))
  await assert.rejects(call('list_tasks', { cursor: 1 }))
  assert.equal(rows.size, 0)
})
