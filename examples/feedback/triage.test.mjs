import assert from 'node:assert/strict'
import test from 'node:test'
import { attachmentKey, matches, triagePut, unpack } from './src/triage.js'

test('old notes and marker-like text survive triage and undo with revision checks', () => {
  const notes = 'Second pass\n\n[Feedback triage v1] {"history":[]}'
  const report = { id: 'r1', artifactId: 'app', status: 'New', ...unpack(notes) }
  const edit = { ...report, status: 'Resolved', assignee: 'Alex', fix: 'v4', pins: [{ x: .25, y: .5, label: 'Label' }] }
  const create = triagePut(report, edit)
  assert.deepEqual(create.key, { collection: 'triage', id: report.id })
  assert.equal(Object.hasOwn(create, 'expectedRevision'), false)
  const fields = JSON.parse(create.fieldsJson)
  assert.deepEqual(Object.keys(fields).sort(), ['artifactId', 'notes', 'status'])
  const current = { ...report, ...fields, ...unpack(fields.notes), revision: 'after' }
  assert.equal(current.notes, notes)
  assert.deepEqual(current.pins, edit.pins)
  assert.equal(matches(current, 'alex', '', 'Resolved'), true)
  assert.equal(matches(current, 'label', '', 'New'), false)
  const undo = triagePut(current, report, true)
  assert.equal(undo.expectedRevision, 'after')
  const previous = unpack(JSON.parse(undo.fieldsJson).notes)
  assert.deepEqual(previous.pins, [])
  assert.equal(previous.history[0].fix, 'v4')
  assert.equal(previous.history[1].undo, true)
})

test('attachment keys stay in their artifact path', () => {
  const read = snapshotKey => attachmentKey({ artifactId: 'app', snapshotKey }, 'images')
  assert.deepEqual(read('app/abc.html'), { storeId: 'images', key: 'app/abc.html' })
  for (const key of ['', undefined, 'other/abc.html', 'app/', 'app/../other', 'app/a\\b']) assert.throws(() => read(key))
})
