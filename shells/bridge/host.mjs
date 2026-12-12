import { mcp, notifications, disconnect, routeURL, readRoute } from './sdk.js'

const frame = document.querySelector('iframe')
const defaultTitle = document.title
window.addEventListener('message', event => {
  if (event.source !== frame.contentWindow || event.origin !== 'null' ||
      event.data?.type !== 'artifact.title' || typeof event.data.title !== 'string') return
  document.title = event.data.title.trim().slice(0, 512) || defaultTitle
})
const url = new URL(location.href)
url.searchParams.set('__build', window.__artifactBuild)
const jobs = new Map()
const device = window.__installable ? { ...notifications, disconnect } : {}

function watchUpdates() {
  const toast = document.querySelector('#update')
  let checking = false
  let ready
  let deferredUntil = 0
  const refresh = document.querySelector('#refresh')
  refresh.onclick = () => check(true)
  document.querySelector('#later').onclick = () => {
    deferredUntil = Date.now() + 30 * 60_000
    toast.hidden = true
  }

  async function download(path) {
    const response = await fetch(path, { signal: AbortSignal.timeout(60_000), redirect: 'error' })
    if (!response.ok) throw Error('Update unavailable')
    return response
  }

  const current = async () => (await download('/_pwa/build')).text()
  async function check(refreshRequested = false) {
    if (checking) return
    checking = true
    refresh.disabled = true
    try {
      const build = await current()
      if (build !== ready) toast.hidden = true
      if (build === window.__artifactBuild || !/^[a-f0-9-]{36}$/.test(build)) return
      if (refreshRequested === true && build === ready && !toast.hidden) return location.reload()
      if (build !== ready) {
        const root = `/builds/${build}/`
        const files = await (await download(root + 'manifest.json')).json()
        for (const file of files) {
          if (file !== 'index.html' && !file.startsWith('assets/')) continue
          const path = file.split('/').map(encodeURIComponent).join('/')
          await (await download(root + path)).arrayBuffer()
        }
        if (build !== await current()) return
        ready = build
        deferredUntil = 0
      }
      toast.hidden = Date.now() < deferredUntil
    } catch {
      // Retry incomplete downloads on the next check.
    } finally {
      refresh.disabled = false
      checking = false
    }
  }
  setInterval(check, 60_000)
  window.addEventListener('online', check)
  window.addEventListener('pageshow', check)
  document.addEventListener('visibilitychange', () => { if (!document.hidden) check() })
  void check()
}

async function handle(port, data) {
  const { id, type, method, alias, paramsJson, stream, args } = data
  if (type === 'cancel') return jobs.get(id)?.abort()
  if (!Number.isSafeInteger(id) || jobs.has(id)) return
  const send = message => port.postMessage({ id, ...message })
  const controller = new AbortController()
  jobs.set(id, controller)
  try {
    if (type === 'device' && Object.hasOwn(device, method)) {
      const value = await device[method](...args)
      send({ type: 'result', resultJson: JSON.stringify(value ?? null) })
    } else if (type === 'request') {
      const response = await fetch(stream ? '/_pwa/stream' : '/_pwa/call', {
        method: 'POST', headers: { 'Content-Type': 'application/json', 'X-Artifact-Build': window.__artifactBuild },
        body: JSON.stringify({ alias, method, paramsJson }), signal: controller.signal,
      })
      if (!response.ok) throw Error((await response.json()).error)
      if (!stream) return send({ type: 'result', resultJson: (await response.json()).resultJson })
      let buffer = ''
      for await (const chunk of response.body.pipeThrough(new TextDecoderStream())) {
        const lines = (buffer + chunk).split('\n')
        buffer = lines.pop()
        for (const line of lines) {
          const msg = JSON.parse(line)
          if (msg.error) throw Error(msg.error)
          send({ type: 'notification', method: msg.method, paramsJson: msg.paramsJson })
        }
      }
      send({ type: 'complete' })
    }
  } catch (error) {
    send({ type: 'error', message: error.message })
  } finally {
    jobs.delete(id)
  }
}

try {
  await mcp.ready()
  window.addEventListener('message', function initialize(event) {
    if (event.source !== frame.contentWindow || event.origin !== 'null' ||
        event.data?.type !== 'bridge.ready') return
    window.removeEventListener('message', initialize)
    const { port1, port2 } = new MessageChannel()
    let dirty = false
    const beforeUnload = event => { if (dirty) event.preventDefault() }
    window.addEventListener('beforeunload', beforeUnload)
    const sync = () => port1.postMessage({ type: 'navigation.change', route: readRoute(location) })
    window.addEventListener('popstate', sync)
    window.addEventListener('hashchange', sync)
    port1.onmessage = ({ data }) => {
      if (data.type === 'bridge.close') {
        for (const job of jobs.values()) job.abort()
        window.removeEventListener('popstate', sync)
        window.removeEventListener('hashchange', sync)
        window.removeEventListener('beforeunload', beforeUnload)
        port1.close()
      } else if (data.type === 'navigation.dirty') {
        dirty = data.dirty === true
      } else if (data.type === 'navigation.sync') {
        if (data.route !== readRoute(location)) sync()
      } else if (data.type === 'navigation.go' && typeof data.replace === 'boolean') {
        try {
          const next = routeURL(data.route, location.origin, location.search)
          if (location.href === next.href) return
          if (data.replace) history.replaceState(null, '', next)
          else history.pushState(null, '', next)
        } catch { sync() }
      } else void handle(port1, data)
    }
    frame.contentWindow.postMessage({ type: 'bridge.initialize', servers: mcp.servers() }, '*', [port2])
  })
  frame.src = url
  if (window.__installable) watchUpdates()
} catch (error) {
  document.body.textContent = error.message
}
