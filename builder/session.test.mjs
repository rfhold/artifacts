import assert from 'node:assert/strict'
import test from 'node:test'
import { follow } from '../shells/bridge/follow.mjs'

const until = async check => { for (let i = 0; i < 200 && !check(); i++) await new Promise(r => setTimeout(r, 10)); assert.ok(check()) }

function stream(signal) {
  let out
  const body = new ReadableStream({ start(controller) { out = controller; signal.addEventListener('abort', () => { try { controller.error(signal.reason) } catch {} }) } })
  return { response: { ok: true, status: 200, body }, line: value => out.enqueue(new TextEncoder().encode(JSON.stringify(value) + '\n')), end: () => out.close() }
}

test('an open page follows its session, reports where it is and connects again', async t => {
  const opened = [], states = [], shown = [], reports = []
  let at = { route: '/', title: 'Faktory' }
  const link = follow({
    open: async (body, signal) => { const s = stream(signal); opened.push({ ...s, body }); return s.response },
    report: async body => { reports.push(body) }, here: () => ({ ...at }),
    go: route => shown.push(route), change: state => states.push(state),
  })
  t.after(link.stop)
  await until(() => opened.length === 1)
  assert.deepEqual(opened[0].body, at)
  at = { route: '/models/case', title: 'Case' }
  link.moved()
  opened[0].line({ page: 'p1' })
  opened[0].line({ state: { link: null, messages: [] } })
  opened[0].line({ goto: '/models/case/sheets' })
  opened[0].line({})
  await until(() => reports.length && shown.length)
  assert.deepEqual(reports, [{ page: 'p1', ...at }])
  assert.deepEqual(shown, ['/models/case/sheets'])
  assert.deepEqual(states, [{ link: null, messages: [] }])
  opened[0].end()
  await new Promise(r => setTimeout(r, 50))
  link.retry()
  await until(() => opened.length === 2)
  assert.deepEqual(states.length, 1, 'a short break keeps the last state')
})

test('a page without edit rights asks once', async () => {
  let asked = 0
  const states = []
  const link = follow({
    open: async () => { asked++; return { ok: false, status: 403 } },
    report: async () => {}, here: () => ({ route: '/', title: '' }), go() {}, change: state => states.push(state),
  })
  await until(() => states.length === 1)
  link.retry()
  await new Promise(r => setTimeout(r, 50))
  assert.deepEqual([asked, states], [1, [null]])
})

test('an app hears about its session and sends through the host', async t => {
  const frame = new EventTarget(), origin = 'https://app.test'
  const { port1: host, port2: child } = new MessageChannel()
  globalThis.window = Object.assign(frame, { parent: { postMessage() {} } })
  globalThis.document = { referrer: `${origin}/` }
  t.after(() => { host.close(); child.close(); delete globalThis.window; delete globalThis.document })
  const { session, mcp } = await import('../shells/bridge/index.mjs?session')
  const seen = []
  const stop = session.subscribe(state => seen.push(state))
  await assert.rejects(session.send({ text: 'Hi' }), /own address/)
  frame.dispatchEvent(Object.assign(new Event('message'), { source: frame.parent, origin, ports: [child], data: { type: 'bridge.initialize', servers: [] } }))
  await mcp.ready()
  const sent = new Promise(resolve => host.on('message', data => data.type === 'device' && resolve(data)))
  const state = { link: { label: 'Bench' }, messages: [] }
  host.postMessage({ type: 'session.change', state })
  await until(() => seen.length === 2)
  assert.deepEqual([seen, session.current()], [[null, state], state])
  const reply = session.send({ text: 'Taller', about: 'Lid' })
  const { id, method, args } = await sent
  assert.deepEqual([method, args], ['session.send', [{ text: 'Taller', about: 'Lid' }]])
  host.postMessage({ type: 'result', id, resultJson: '{"linked":true}' })
  assert.deepEqual(await reply, { linked: true })
  stop()
})

test('an app starts from the data it kept and hands back what changed', async t => {
  const frame = new EventTarget(), origin = 'https://app.test'
  const { port1: host, port2: child } = new MessageChannel()
  globalThis.window = Object.assign(frame, { parent: { postMessage() {} } })
  globalThis.document = { referrer: `${origin}/` }
  t.after(() => { host.close(); child.close(); delete globalThis.window; delete globalThis.document })
  const { kept, keep } = await import('../shells/bridge/index.mjs?kept')
  const saved = []
  host.on('message', data => data.type === 'memory.keep' && saved.push(data.value))
  const first = kept()
  frame.dispatchEvent(Object.assign(new Event('message'), { source: frame.parent, origin, ports: [child], data: { type: 'bridge.initialize', servers: [], kept: '{"rows":[1]}' } }))
  assert.deepEqual(await first, { rows: [1] })
  keep({ rows: [1] })
  keep({ rows: [1, 2] })
  await until(() => saved.length === 1)
  assert.deepEqual([saved, await kept()], [['{"rows":[1,2]}'], { rows: [1, 2] }])
})
