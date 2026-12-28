import test from 'node:test'
import assert from 'node:assert/strict'
import { mapLimit, cursorPage, tiles, orderedClusters } from './src/investigation.js'

test('fleet search bounds concurrency, captures partial failures and stops scheduling on cancellation', async () => {
  const controller = new AbortController()
  let running = 0
  let peak = 0
  const jobs = Array.from({ length: 96 }, (_, i) => async () => {
    peak = Math.max(peak, ++running)
    await Promise.resolve()
    --running
    if (i === 19) throw Error('unreachable')
    return i
  })
  const results = await mapLimit(jobs, 4, controller.signal)
  assert.equal(peak, 4)
  assert.equal(results[19].status, 'rejected')
  assert.equal(results[95].value, 95)
  controller.abort()
  assert.deepEqual(await mapLimit(jobs, 4, controller.signal), [])
})

test('large samples stay bounded and disappearing objects return to a valid page', () => {
  const rows = Array.from({ length: 10001 }, (_, i) => i)
  assert.equal(tiles(rows, 0, 50).items.length, 50)
  assert.deepEqual(tiles(rows, 10000, 50), { start: 10000, items: [10000], more: false })
  assert.deepEqual(tiles(rows.slice(0, 10), 10000, 50).items, rows.slice(0, 10))
  assert.equal(cursorPage({ scope: 'one/alpha', cursor: 'a' }, 'two/alpha'), undefined)
})

test('metric order keeps unreported observations last', () => {
  const list = [{ name: 'b', metrics: { data: { memory: 0 } } }, { name: 'c' }, { name: 'a', metrics: { memory: { value: 70 } } }]
  assert.deepEqual(orderedClusters(list, 'memory', -1).map(c => c.name), ['a', 'b', 'c'])
  assert.deepEqual(orderedClusters(list, 'memory', 1).map(c => c.name), ['b', 'a', 'c'])
})
