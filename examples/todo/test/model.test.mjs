import test from 'node:test'
import assert from 'node:assert/strict'
import { allTasks, definition, due, reminderId, routeTarget, taskRoute } from '../src/model.ts'
import { H, MIN, STOPS, levelOf, parse, stopAt } from '../src/time.js'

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

test('one line sets a task and its time', t => {
  const now = +new Date('2030-01-07T15:10:00') // A Monday.
  t.mock.timers.enable({ apis: ['Date'], now })
  const on = (day, time) => +new Date(`2030-01-${day}T${time}:00`)
  assert.deepEqual(parse(' Buy milk '), { title: 'Buy milk', at: null })
  assert.deepEqual(parse('stretch in 20m'), { title: 'stretch', at: now + 20 * MIN })
  assert.deepEqual(parse('stretch 1.5 hours'), { title: 'stretch', at: now + 1.5 * H })
  assert.deepEqual(parse('call at 3:30'), { title: 'call', at: on('07', '15:30') })
  assert.deepEqual(parse('call at 3:30 am'), { title: 'call', at: on('08', '03:30') })
  assert.deepEqual(parse('call tomorrow at 8am'), { title: 'call', at: on('08', '08:00') })
  assert.deepEqual(parse('call tomorrow'), { title: 'call', at: on('08', '09:00') })
  assert.deepEqual(parse('water plants daily'), { title: 'water plants', at: on('08', '09:00'), every: 'daily' })
  assert.deepEqual(parse('bins every monday at 7pm'), { title: 'bins', at: on('07', '19:00'), every: 'weekly' })
  assert.deepEqual(parse('bins every monday at 7am'), { title: 'bins', at: on('14', '07:00'), every: 'weekly' })
  assert.deepEqual(parse('meet at 45'), { title: 'meet at 45', at: null })
})

test('the slider level matches the time it sets', () => {
  for (const [i, minutes] of STOPS.entries()) {
    assert.equal(stopAt(i / (STOPS.length - 1)), minutes)
    if (minutes) assert.ok(Math.abs(levelOf(Date.now() + minutes * MIN) - i / (STOPS.length - 1)) < .01)
  }
  assert.equal(levelOf(null), 0)
  assert.equal(levelOf(Date.now() + 100 * H), 1)
})

test('reminders name the task, link to it and keep their repeat', () => {
  const at = +new Date('2030-01-07T23:30:00')
  const once = definition('r', 'store', { id: 'original', title: 'x'.repeat(200), at })
  assert.equal(once.trigger.at, at)
  assert.deepEqual(once.task, { id: 'original', collection: 'todos', storeId: 'store' })
  assert.deepEqual(once.action.notify, { title: 'x'.repeat(60), url: '/todos/original', tag: 'r' })
  for (const [every, cron] of [['daily', '30 23 * * *'], ['weekly', '30 23 * * 1']]) {
    const repeat = definition('r', 'store', { id: 'a', title: 'a', at, every })
    assert.equal(repeat.trigger.cron, cron)
    assert.deepEqual(due({ status: 'active', nextAt: at, definition: repeat }), { at, every })
  }
  assert.deepEqual(due({ status: 'cancelled', nextAt: null, definition: once }), { at: null, every: undefined })
  assert.deepEqual(due(), { at: null, every: undefined })
})
