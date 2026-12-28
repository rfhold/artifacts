import test from 'node:test'
import assert from 'node:assert/strict'
import { allTasks, definition, left, reminderId, routeTarget, shortcut, taskRoute, taskTrigger, viewFor } from '../src/model.ts'

test('two devices choose the same bounded intent ID for a task, distinct across stores', async () => {
  const task = '雪'.repeat(40)
  const id = await reminderId('store', task)
  assert.equal(await reminderId('store', task), id)
  assert.notEqual(await reminderId('other', task), id)
  assert.notEqual(await reminderId('store', task + '2'), id)
  assert.match(id, /^reminder-[0-9a-f]{64}$/)
})

test('route links preserve legacy IDs and ignore malformed URL escapes', () => {
  for (const id of ['abc', 'task-123', 'Cafe #1', '雪%']) assert.equal(routeTarget(taskRoute(id)), id)
  assert.equal(routeTarget('/todos/%ZX'), undefined)
  assert.equal(routeTarget('/todos/one/two'), undefined)
})

test('the list follows pagination, handles duplicates and rejects cursor loops', async () => {
  const call = async (name, { cursor }) => {
    assert.equal(name, 'list_tasks')
    return cursor ? { records: [{ id: 'a', revision: 'new' }], nextCursor: '' }
      : { records: [{ id: 'a' }], nextCursor: 'next' }
  }
  assert.deepEqual(await allTasks(call), [{ id: 'a', revision: 'new' }])
  await assert.rejects(allTasks(async () => ({ records: [], nextCursor: 'same' })), /Refresh/)
})

test('Today and Upcoming use local midnight and persisted deadlines', () => {
  const now = +new Date('2030-01-07T23:30:00')
  const task = { fields: { completed: false } }
  assert.equal(viewFor(task, undefined, now), 'Today')
  assert.equal(viewFor(task, { nextAt: now + 10 * 60_000 }, now), 'Today')
  assert.equal(viewFor(task, { nextAt: now + 30 * 60_000 }, now), 'Upcoming')
  assert.equal(viewFor({ fields: { completed: true } }, undefined, now), 'Completed')
  assert.equal(left({ nextAt: now + 30_001 }, now), 31)
  assert.equal(left({ nextAt: now + 30_001 }, now + 60_000), 0)
  assert.equal(left({ nextAt: null, remainingMs: 240_000 }, now + 60_000), 240)
})

test('one-time and repeating task alerts keep private titles off the lock screen', () => {
  const now = +new Date('2030-01-07T23:30:00')
  assert.equal(shortcut(60, now), '2030-01-08T00:30')
  assert.equal(shortcut(0, now), '2030-01-08T09:00')
  const trigger = taskTrigger(shortcut(30, now), 'once', now)
  assert.equal(trigger.at, now + 30 * 60_000)
  assert.equal(taskTrigger(shortcut(0, now), 'weekly', now).cron, '0 9 * * 2')
  assert.equal(taskTrigger(shortcut(0, now), 'daily', now).cron, '0 9 * * *')
  assert.throws(() => taskTrigger('2030-01-05T10:00', 'once', now), /future/)
  assert.throws(() => taskTrigger('', 'once', now), /valid/)
  const task = { id: 'original', collection: 'todos', storeId: 'fixture' }
  const reminder = definition('r', trigger, task)
  assert.deepEqual(reminder.task, task)
  assert.deepEqual(reminder.action.notify, { title: 'Todo reminder', url: '/todos/original', tag: 'r' })
  const timer = definition('focus', { timezone: 'UTC', after: '25m' })
  assert.equal('task' in timer, false)
  assert.equal(timer.action.notify.url, '/timers')
})
