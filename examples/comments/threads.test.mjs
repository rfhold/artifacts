import assert from 'node:assert/strict'
import { registerHooks } from 'node:module'
import test from 'node:test'
import manifest from './stores.json' with { type: 'json' }

const hooks = registerHooks({
  resolve(name, context, next) {
    if (name === 'shell:bridge') return { shortCircuit: true, url: 'data:text/javascript,export const mcp = {}' }
    return next(name, context)
  },
})
const { mcp } = await import('shell:bridge')
const { conversations, matches, sourceLink } = await import('./src/threads.js')
hooks.deregister()

const thread = {
  id: 'docs:abc', artifactId: 'docs', artifactTitle: 'Docs', origin: 'https://docs.example',
  resourceId: 'page', title: 'Page', path: '/guide/start', scopes: ['guide'],
  anchor: 'intro', excerpt: 'Introduction', resolved: false,
}

function checkFields(collection, fields) {
  const types = Object.fromEntries(Object.entries(fields).map(([k, v]) => [k, typeof v]))
  assert.deepEqual(types, manifest.schemas.conversations[collection])
}

test('private creation, shared replies, independent revisions and reopening', async t => {
  const data = { threads: new Map(), comments: new Map() }
  const batches = []
  let actor = 'user-1'
  let rows, error
  mcp.ready = async () => {}
  mcp.server = () => ({
    callTool({ name, arguments: args }) {
      if (name === 'find_records') {
        const all = [...data[args.collection].values()]
        const start = Number(args.cursor)
        return { structuredContent: {
          records: all.slice(start, start + 1), nextCursor: start + 1 < all.length ? String(start + 1) : '',
        } }
      }
      assert.equal(name, 'write_batch')
      batches.push(args.mutations.map(m => m.put.key.collection))
      for (const { put } of args.mutations) {
        const { collection, id } = put.key
        const prev = data[collection].get(id)
        assert.equal(put.expectedRevision, prev?.revision)
        const fields = JSON.parse(put.fieldsJson)
        assert.ok(!('authorId' in fields))
        fields.authorId = prev ? JSON.parse(prev.fieldsJson).authorId : actor
        checkFields(collection, fields)
        data[collection].set(id, { key: put.key, revision: String(batches.length), fieldsJson: JSON.stringify(fields) })
      }
      return { structuredContent: {} }
    },
  })
  const db = conversations({ storeId: 'fixture', artifactId: 'docs' }, r => rows = r, e => error = e)
  t.after(() => db.destroy())
  await db.save({ ...thread, authorId: 'forged' }, 'Private note')
  assert.equal(error, '')
  assert.equal(rows[0].visibility, 'private')
  assert.equal(rows[0].messages[0].author, 'user-1')
  await db.save({ ...thread, id: 'docs:shared', visibility: 'shared' }, 'Question')
  const shared = rows.find(r => r.visibility === 'shared')
  actor = 'user-2'
  await db.save(shared, 'Answer')
  await db.save(shared, 'Another reply from the same snapshot')
  const current = rows.find(r => r.id === shared.id)
  assert.equal(current.revision, shared.revision)
  assert.deepEqual(current.messages.map(m => m.author).sort(), ['user-1', 'user-2', 'user-2'])
  await db.save({ ...current, resolved: true })
  await db.save(rows.find(r => r.resolved), 'Reopen')
  assert.equal(rows.find(r => r.id === shared.id).resolved, false)
  assert.deepEqual(batches, [
    ['threads', 'comments'], ['threads', 'comments'], ['comments'], ['comments'], ['threads'], ['threads', 'comments'],
  ])
})

// Offline staging only. Historical names cannot establish who owns a row.
function rehearse(legacy) {
  const threads = new Map()
  const comments = new Map()
  for (const row of legacy) {
    const { id } = row.key
    const { messages, ...fields } = JSON.parse(row.fieldsJson)
    const entries = JSON.parse(messages)
    assert.ok(Array.isArray(entries) && entries.length && !threads.has(id))
    threads.set(id, { ...fields, visibility: 'private' })
    for (const [i, { author, body, at }] of entries.entries()) {
      assert.ok([author, body, at].every(s => typeof s === 'string'))
      comments.set(`${id}:${i}`, { threadId: id, artifactId: fields.artifactId, legacyName: author, body, at })
    }
  }
  return { threads, comments }
}

test('offline legacy copies reconcile every message and retain anchors and links', () => {
  const { id, ...fields } = thread
  const messages = [
    { author: 'Sam', body: 'First', at: '2025-01-01T00:00:00Z' },
    { author: 'Guest', body: 'Second', at: '2025-01-02T00:00:00Z' },
  ]
  const legacy = [id, 'docs:def'].map((key, i) => ({
    key: { collection: 'threads', id: key },
    fieldsJson: JSON.stringify({ ...fields, scopes: JSON.stringify(fields.scopes),
      updated: messages.at(-1).at, messages: JSON.stringify(messages.slice(i)) }),
  }))
  const copy = structuredClone(legacy)
  const { threads, comments } = rehearse(copy)
  assert.deepEqual(copy, legacy)
  assert.equal(threads.size, 2)
  assert.equal(comments.size, 3)
  for (const row of legacy) {
    const saved = threads.get(row.key.id)
    assert.equal(saved.visibility, 'private')
    assert.equal(saved.anchor, thread.anchor)
    assert.ok(!('authorId' in saved))
    checkFields('threads', { ...saved, authorId: 'fixture' })
    const linked = [...comments.values()].filter(c => c.threadId === row.key.id)
    assert.deepEqual(linked.map(c => {
      assert.ok(!('authorId' in c))
      checkFields('comments', { ...c, authorId: 'fixture' })
      return { author: c.legacyName, body: c.body, at: c.at }
    }), JSON.parse(JSON.parse(row.fieldsJson).messages))
  }
  const restored = { ...threads.get(id), id, scopes: JSON.parse(threads.get(id).scopes) }
  assert.ok(matches(restored, { scope: 'guide', resourceId: 'page', pathPrefix: '/guide' }))
  assert.equal(sourceLink(restored), 'https://docs.example/guide/start#comment=docs%3Aabc')
  assert.throws(() => rehearse([...copy, copy[0]]))
})
