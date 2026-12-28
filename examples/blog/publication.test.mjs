import assert from 'node:assert/strict'
import test from 'node:test'
import { cover, monthDays, mutation, postPath, releaseInstant, selectedPost } from './src/publication.js'

test('links, comment anchors and covers are stable for existing post IDs', () => {
  for (const id of ['slug', '99/abc', '100%?', 'Résumé']) {
    assert.equal(selectedPost(postPath(id) + '#comment=abc'), id)
    assert.deepEqual(cover(id), cover(selectedPost(postPath(id))))
  }
  assert.equal(selectedPost('/posts/%GG'), '')
})

test('publishing sends only the legacy fields, preserving body bytes and revision', () => {
  const draft = { id: 'story', title: ' A ', body: ' Body\n', date: '2030-02-05T09:00', utc: true }
  const key = { collection: 'posts', id: 'story' }
  const fieldsJson = JSON.stringify({ title: 'A', body: ' Body\n' })
  assert.deepEqual(mutation(draft), { put: { key, fieldsJson } })
  assert.throws(() => mutation(draft, true))
  draft.revision = 'r1'
  assert.deepEqual(mutation(draft), { put: { key, fieldsJson, expectedRevision: 'r1' } })
  assert.deepEqual(mutation(draft, true), { delete: { key, expectedRevision: 'r1' } })
})

test('calendar supports leap dates, UTC and local time and rejects invalid wall times', () => {
  assert.deepEqual(monthDays(2024, 1).at(-1), { date: '2024-02-29', column: 5 })
  assert.equal(releaseInstant('2024-02-29T23:54', true), '2024-02-29T23:54:00.000Z')
  assert.equal(releaseInstant('2023-02-29T23:54', true), undefined)
  const tz = process.env.TZ
  try {
    process.env.TZ = 'America/New_York'
    assert.equal(releaseInstant('2024-02-29T23:54', false), '2024-03-01T04:54:00.000Z')
    assert.equal(releaseInstant('2024-03-10T02:30', false), undefined)
  } finally {
    if (tz === undefined) delete process.env.TZ
    else process.env.TZ = tz
  }
})
