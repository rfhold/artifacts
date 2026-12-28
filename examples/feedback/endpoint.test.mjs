import assert from 'node:assert/strict'
import test from 'node:test'
import manifest from './artifact.json' with { type: 'json' }
import reports from './server/reports.js'
import snapshot from './server/snapshot.js'
import triage from './server/triage.js'
import resolve from './server/resolve.js'
import { triagePut, unpack } from './src/triage.js'

const artifactId = 'app'
const id = 'app:report'
const report = { id, revision: 'a', fields: {
  artifactId, version: 3, artifactTitle: 'Demo', category: 'Bug', message: 'broken', title: 'Home',
  timestamp: '2026-01-01T08:00:00Z', snapshotKey: 'app/page.html', url: 'private URL',
} }
const review = { id, revision: 'b', fields: { artifactId, status: 'In review', notes: 'Reproduced' } }
const input = {
  id, artifactId, expectedRevision: 'b', resolvedAt: '2026-02-02T12:00:00Z', fixVersion: 4,
  reportCursor: 'r', triageCursor: 't',
}

function fixture({ submission = report, row = review, deny = false, conflict = false } = {}) {
  const writes = []
  const reads = []
  return { writes, reads, store(name) {
    if (name === 'snapshots') return { async readObject({ key }) {
      reads.push(key)
      if (deny) throw Error('denied')
      return { object: { key: { key }, contentType: 'text/html; charset=utf-8', revision: 'c' }, data: 'YWJj' }
    } }
    if (name === 'reports') return { find: async ({ cursor }) =>
      cursor === 'r' ? { records: [submission] } : { records: [], nextCursor: 'r' } }
    assert.equal(name, 'triage')
    return {
      find: async ({ cursor }) => cursor === 't' ? { records: row ? [row] : [] } : { records: [], nextCursor: 't' },
      async update(request) {
        writes.push(request)
        if (conflict) throw Error('conflict')
        return { ...request, revision: 'new' }
      },
    }
  } }
}

test('private Feedback grants update only on triage, and search omits URLs and snapshot keys', async () => {
  assert.equal(manifest.external, false)
  assert.deepEqual(Object.values(manifest.stores).map(s => [s.alias, s.collection, s.operations]), [
    ['artifacts', 'feedback', ['find']], ['artifacts', 'triage', ['find', 'update']],
    ['artifacts', 'objects', ['readObject']],
  ])
  assert.equal(manifest.stores.reports.id, manifest.stores.triage.id)
  const ctx = fixture()
  const { nextCursor } = await reports(ctx, {})
  const page = await reports(ctx, { query: 'BROKEN', artifactId, cursor: nextCursor })
  assert.equal(page.reports[0].reportCursor, 'r')
  assert.doesNotMatch(JSON.stringify(page), /private URL|page.html/)
  assert.deepEqual((await reports(ctx, { artifactId: 'other', cursor: 'r' })).reports, [])
  assert.deepEqual(ctx.reads, [])
  const { triage: result } = await triage(ctx, { id, cursor: (await triage(ctx, { id })).nextCursor })
  assert.equal(result.triageCursor, 't')
  assert.equal(result.revision, 'b')
})

test('attachment lookup requires an accessible report in the same app and a separate read grant', async () => {
  const args = { id, reportCursor: 'r' }
  const ctx = fixture()
  assert.equal((await snapshot(ctx, args)).data, 'YWJj')
  assert.deepEqual(ctx.reads, ['app/page.html'])
  await assert.rejects(snapshot(fixture({ deny: true }), args), /denied/)
  await assert.rejects(snapshot(ctx, { id: 'unknown', reportCursor: 'r' }), /unavailable/)
  for (const snapshotKey of ['', 'other/x.html', 'app/../x.html', 'app/%2F.html', 'app/file.txt']) {
    const bad = fixture({ submission: { id, fields: { artifactId, snapshotKey } } })
    await assert.rejects(snapshot(bad, args))
    assert.deepEqual(bad.reads, [])
  }
})

test('resolution preserves legacy notes, assignments, pins and history in the UI format', async () => {
  const pins = [{ x: 0.5, y: 0.1, label: 'Menu' }]
  const edit = { ...unpack(review.fields.notes), status: 'In review', assignee: 'A', pins }
  const put = triagePut({ id, artifactId, history: [] }, edit)
  for (const row of [review, { ...review, fields: JSON.parse(put.fieldsJson) }]) {
    const ctx = fixture({ row })
    const result = await resolve(ctx, input)
    assert.deepEqual(result, { id, artifactId, fixVersion: 4, status: 'Resolved', revision: 'new' })
    assert.equal(ctx.writes.length, 1)
    const [update] = ctx.writes
    assert.equal(update.revision, 'b')
    assert.equal(update.id, id)
    assert.equal(update.fields.artifactId, artifactId)
    const current = unpack(update.fields.notes)
    const previous = unpack(row.fields.notes)
    assert.equal(current.notes, 'Reproduced')
    assert.deepEqual(current.pins, previous.pins)
    assert.equal(current.assignee, previous.assignee)
    assert.equal(current.fix, '4')
    assert.deepEqual(current.history.slice(0, -1), previous.history)
    assert.equal(current.history.at(-1).time, '2026-02-02T12:00:00.000Z')
  }
})

test('stale, absent, mismatched and invalid resolutions never write; concurrent failure never retries', async () => {
  for (const patch of [{ expectedRevision: 'stale' }, { artifactId: 'other' }, { fixVersion: 1 },
    { reportCursor: '' }, { resolvedAt: '2026-02-30T12:00:00Z' }]) {
    const ctx = fixture()
    await assert.rejects(resolve(ctx, { ...input, ...patch }))
    assert.deepEqual(ctx.writes, [])
  }
  for (const row of [null, { ...review, fields: { ...review.fields, artifactId: 'other' } },
    { ...review, fields: { ...review.fields, status: 'Resolved' } }]) {
    const ctx = fixture({ row })
    await assert.rejects(resolve(ctx, input))
    assert.deepEqual(ctx.writes, [])
  }
  const ctx = fixture({ conflict: true })
  await assert.rejects(resolve(ctx, input), /conflict/)
  assert.equal(ctx.writes.length, 1)
})
