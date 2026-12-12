import assert from 'node:assert/strict'
import { once } from 'node:events'
import test from 'node:test'

function browser(t, href) {
  const writes = []
  globalThis.window = new EventTarget()
  window.parent = window
  globalThis.location = new URL(href)
  globalThis.history = {
    pushState(_, __, url) { writes.push(['push', url.href]); location.href = url },
    replaceState(_, __, url) { writes.push(['replace', url.href]); location.href = url },
  }
  t.after(() => {
    delete globalThis.window
    delete globalThis.document
    delete globalThis.location
    delete globalThis.history
  })
  return writes
}

test('standalone navigation preserves the preview root and observes back without a second write', async t => {
  const start = 'https://app.test/builds/123/guides/start.md#top'
  const writes = browser(t, start)
  const { navigation } = await import('../shells/bridge/navigation.mjs?preview')
  const seen = []
  const stop = navigation.subscribe(route => seen.push(route))
  navigation.push('/one two.md')
  navigation.push('/one%20two.md')
  navigation.replace('/one%20two.md#about')
  location.href = start
  window.dispatchEvent(new Event('popstate'))
  window.dispatchEvent(new Event('hashchange'))
  stop()
  assert.deepEqual(writes, [
    ['push', 'https://app.test/builds/123/one%20two.md'],
    ['replace', 'https://app.test/builds/123/one%20two.md#about'],
  ])
  assert.deepEqual(seen, ['/guides/start.md#top', '/one%20two.md', '/one%20two.md#about', '/guides/start.md#top'])
  for (const bad of ['//other.test', '/\\other.test', '/%2e./escape', '/a?version=2', 'https://other.test']) {
    assert.throws(() => navigation.push(bad), /Invalid artifact route/)
  }
})

test('reserved file paths survive a runtime refresh without requesting platform assets', async t => {
  browser(t, 'https://install.test/')
  const { navigation } = await import('../shells/bridge/navigation.mjs?install')
  for (const route of ['/assets/guide.md#part', '/builds/guide.md', '/_pwa/icon', '/100%25.md']) {
    navigation.push(route)
    assert.equal(location.pathname, '/')
    const refreshed = await import('../shells/bridge/navigation.mjs?refresh=' + encodeURIComponent(route))
    assert.equal(refreshed.navigation.current(), route)
  }
})

test('launch navigation uses the private port and keeps the host version in links', async t => {
  const path = '/launch/docs/guide.md?version=4#start'
  const writes = browser(t, `https://app.test/builds/123/#launch=${encodeURIComponent(path)}`)
  globalThis.document = { referrer: 'https://config.test/' }
  const { port1, port2 } = new MessageChannel()
  t.after(() => { port1.close(); port2.close() })
  const messages = []
  window.parent = { postMessage: (...args) => messages.push(args) }
  const { navigation } = await import('../shells/bridge/navigation.mjs?launch')
  assert.deepEqual(messages, [[{ type: 'bridge.ready' }, 'https://config.test']])
  assert.equal(navigation.current(), '/guide.md#start')
  assert.equal(navigation.href('/ref.md#x'), 'https://config.test/launch/docs/ref.md?version=4#x')
  const next = async () => (await once(port1, 'message'))[0]
  window.dispatchEvent(Object.assign(new Event('message'), {
    source: window.parent, origin: 'https://config.test', ports: [port2],
    data: { type: 'bridge.initialize', servers: [] },
  }))
  assert.equal((await next()).type, 'bridge.initialized')
  assert.equal((await next()).type, 'navigation.sync')
  navigation.setDirty(true)
  assert.deepEqual(await next(), { type: 'navigation.dirty', dirty: true })
  navigation.push('/ref.md#x')
  assert.deepEqual(await next(), { type: 'navigation.go', route: '/ref.md#x', replace: false })
  navigation.replace('/ref.md')
  assert.deepEqual(await next(), { type: 'navigation.go', route: '/ref.md', replace: true })
  const link = { href: navigation.href('/native.md'), hasAttribute: () => false }
  const click = new Event('click', { cancelable: true })
  window.closest = () => link
  window.dispatchEvent(click)
  assert.equal(click.defaultPrevented, true)
  assert.deepEqual(await next(), { type: 'navigation.go', route: '/native.md', replace: false })
  const seen = []
  navigation.subscribe(route => seen.push(route))
  port1.postMessage({ type: 'navigation.change', route: '/guide.md#start' })
  await once(port2, 'message')
  assert.deepEqual(seen, ['/native.md', '/guide.md#start'])
  assert.deepEqual(writes, [])
})
