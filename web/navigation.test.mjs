import assert from 'node:assert/strict'
import { once } from 'node:events'
import test from 'node:test'
import { tsImport } from 'tsx/esm/api'

test('the launch host scopes history changes to an initialized frame and pinned version', async t => {
  globalThis.location = new URL('https://config.test/launch/docs/nested?version=2')
  globalThis.window = new EventTarget()
  const writes = []
  globalThis.history = {
    pushState(_, __, url) { location.href = url; writes.push('push') },
    replaceState(_, __, url) { location.href = url; writes.push('replace') },
  }
  const { attachBridge } = await tsImport('./src/lib/bridge.ts', import.meta.url)
  const frame = new EventTarget()
  let port
  frame.contentWindow = {
    postMessage(_, origin, ports) {
      assert.equal(origin, '*')
      port = ports[0]
    },
  }
  const launch = { iframeUrl: 'https://docs.test/builds/123/', bindings: [], launchId: 'abc' }
  const stop = attachBridge(frame, launch, () => assert.fail())
  t.after(() => {
    stop()
    port?.close()
    delete globalThis.window
    delete globalThis.location
    delete globalThis.history
  })
  const ready = (origin, source = frame.contentWindow) => window.dispatchEvent(Object.assign(new Event('message'), {
    source, origin, data: { type: 'bridge.ready' },
  }))
  ready('https://other.test')
  ready('null', {})
  ready('https://docs.test')
  assert.equal(port, undefined)
  ready('null')
  const go = (route, replace = false) => port.postMessage({ type: 'navigation.go', route, replace })
  go('/before-init')
  port.postMessage({ type: 'bridge.initialized' })
  for (const bad of ['//other.test', '/../other', '/%2e./other', '/x?version=1', '/x\\z']) go(bad)
  go('/guide.md#intro')
  go('/guide.md#intro')
  go('/two.md', true)
  port.postMessage({ type: 'navigation.sync' })
  assert.deepEqual((await once(port, 'message'))[0], { type: 'navigation.change', route: '/two.md' })
  assert.equal(location.href, 'https://config.test/launch/docs/two.md?version=2')
  assert.deepEqual(writes, ['push', 'replace'])
  location.href = 'https://config.test/launch/docs/guide.md?version=2#intro'
  window.dispatchEvent(new Event('popstate'))
  assert.equal((await once(port, 'message'))[0].route, '/guide.md#intro')
})
