import { mcp, notifications, registerPush, disconnect, routeURL, readRoute } from './sdk.js'
import { offerPdf } from './save.js'
import { follow } from './follow.js'

const frame = document.querySelector('iframe')
const notice = document.querySelector('#account')
if (notice) notice.querySelector('button').onclick = () => notice.classList.add('compact')
const account = document.querySelector('a[href="/_pwa/sign-in"]')
let link
function syncAccount() {
  link?.moved()
  if (!account) return
  account.search = new URLSearchParams({ next: location.pathname + location.search + location.hash }).toString()
}
syncAccount()
window.addEventListener('popstate', syncAccount)
window.addEventListener('hashchange', syncAccount)
const defaultTitle = document.title
function retitle(title) {
  document.title = title.trim().slice(0, 512) || defaultTitle
  link?.moved()
}
if (typeof window.__artifactTitle === 'string') retitle(window.__artifactTitle)
window.addEventListener('message', event => {
  if (event.source !== frame.contentWindow || event.origin !== 'null' ||
      event.data?.type !== 'artifact.title' || typeof event.data.title !== 'string') return
  retitle(event.data.title)
})
const buildId = window.__artifactBuild
window.__artifactBuild = `${buildId}.${window.__artifactDevice}`
const jobs = new Map()
// What an update must not interrupt.
const using = { dirty: false, typing: false, calls: 0, last: Date.now() }
window.addEventListener('message', ({ source, origin, data }) => {
  if (source !== frame.contentWindow || origin !== 'null' || data?.type !== 'artifact.active') return
  using.last = Date.now()
  using.typing = data.typing === true
})
const quiet = () => !using.dirty && !using.typing && !using.calls && (document.hidden || Date.now() - using.last > 30_000)
const device = {
  ...(window.__deviceFeatures && { ...notifications, subscribe, intent,
    disconnect: () => disconnect().finally(() => forget('')) }),
  'session.send': sendMessage,
}

async function request(route, body) {
  const response = await fetch(`/_pwa/${route}`, {
    method: 'POST', credentials: 'same-origin', redirect: 'error',
    headers: { 'Content-Type': 'application/json', 'X-Artifact-Build': window.__artifactBuild },
    body: JSON.stringify(body),
  })
  const result = await response.json().catch(() => null)
  if (!response.ok || !result || result.error) throw Error(result?.error || 'Unable to process this request')
  return result
}

// Only a person's click or key press may message their agent, never the app by itself.
function sendMessage(message) {
  if (!navigator.userActivation.isActive) throw Error('Press Send to message the session.')
  return request('send', { text: message?.text, about: message?.about, route: readRoute(location) })
}

function followSession(port, go) {
  link = follow({
    go,
    here: () => ({ route: readRoute(location), title: document.title.slice(0, 200) }),
    report: at => request('page', at),
    change: state => port.postMessage({ type: 'session.change', state }),
    open: (at, signal) => fetch('/_pwa/follow', {
      method: 'POST', credentials: 'same-origin', redirect: 'error', signal,
      headers: { 'Content-Type': 'application/json', 'X-Artifact-Build': window.__artifactBuild },
      body: JSON.stringify(at),
    }),
  })
  window.addEventListener('online', link.retry)
  document.addEventListener('visibilitychange', () => { if (!document.hidden) link.retry() })
}

// The browser's own permission prompt is the only question anyone is asked.
async function enroll(required) {
  const permission = notifications.permission() === 'default'
    ? await notifications.requestPermission() : notifications.permission()
  if (permission === 'granted') await registerPush().catch(error => { if (required) throw error })
  else if (required) throw Error('Allow notifications for this app in your browser settings')
}

async function intent(body) {
  if (!['create', 'update', 'resume', 'snooze', 'enableDelivery'].includes(body?.op)) return request('intents', body)
  if (body.op === 'enableDelivery') {
    await enroll(true)
    return request('intents', body)
  }
  // An unanswered prompt must not hold up the reminder. Enrolling later covers it.
  const permission = notifications.permission() === 'default'
    ? notifications.requestPermission() : Promise.resolve(notifications.permission())
  permission.catch(() => {})
  const saved = await request('intents', body)
  permission.then(state => state === 'granted' && registerPush()).catch(() => {})
  return saved
}

async function subscribe(rule) {
  await enroll(true)
  await request('subscribe', rule)
}

function memory(change) {
  let saved = {}
  try { saved = JSON.parse(localStorage.getItem('artifact.memory')) ?? {} } catch { /* Start again. */ }
  if (!change) return saved
  const { key, value } = change
  if (typeof key !== 'string' || typeof value !== 'string' || key.length > 64 || value.length > 2048) return
  const next = { ...saved, [key]: value }
  if (Object.keys(next).length <= 32) localStorage.setItem('artifact.memory', JSON.stringify(next))
}

// The last data an app showed, for its next open. Another session or build never sees it.
const KEPT = 'artifact.kept.'
function forget(except) {
  try {
    for (const key of Object.keys(localStorage)) if (key.startsWith(KEPT) && key !== except) localStorage.removeItem(key)
  } catch { /* Storage can be blocked. */ }
}
function snapshot(value) {
  const key = `${KEPT}${window.__artifactBuild}`
  try {
    if (value === undefined) {
      forget(key)
      return localStorage.getItem(key)
    }
    if (typeof value === 'string' && value.length <= 1_000_000) localStorage.setItem(key, value)
    else localStorage.removeItem(key)
  } catch { /* Storage can be blocked or full. */ }
  return null
}

// A new version is downloaded in the background and then opens by itself, once nobody would notice.
function watchUpdates() {
  let checking = false
  let ready

  async function download(path) {
    const response = await fetch(path, {
      headers: { 'X-Artifact-Device': window.__artifactDevice },
      signal: AbortSignal.timeout(60_000), redirect: 'error',
    })
    if ([401, 403].includes(response.status)) {
      forget('')
      location.reload()
    }
    if (!response.ok) throw Error('Update unavailable')
    return response
  }

  const current = async () => (await download('/_pwa/build')).text()
  // Each version gets one try, so a page that will not move on never loops.
  function open() {
    try {
      if (sessionStorage.getItem('artifact.opened') === ready) return
      sessionStorage.setItem('artifact.opened', ready)
    } catch { return }
    location.reload()
  }
  async function check() {
    if (checking) return
    checking = true
    try {
      const build = await current()
      if (build === buildId || !/^[a-f0-9-]{36}$/.test(build)) {
        ready = undefined
        return
      }
      if (build !== ready) {
        const next = await (await download('/_pwa/prefetch')).json()
        if (next.build !== build || !/^[a-f0-9]{64}$/.test(next.frame)) return
        for (const file of next.files) {
          if (!file.startsWith('assets/')) continue
          const path = file.split('/').map(encodeURIComponent).join('/')
          await (await download(`/builds/${build}/_frame/${next.frame}/${path}`)).arrayBuffer()
        }
        if (build !== await current()) return
        ready = build
      }
      if (quiet()) open()
    } catch {
      // Retry incomplete downloads on the next check.
    } finally {
      checking = false
    }
  }
  setInterval(check, 60_000)
  setInterval(() => { if (ready && quiet()) void check() }, 5000)
  window.addEventListener('online', check)
  window.addEventListener('pageshow', check)
  document.addEventListener('visibilitychange', () => { if (ready || !document.hidden) check() })
  void check()
}

async function handle(port, data) {
  const { id, type, method, alias, paramsJson, stream, args } = data
  if (type === 'cancel') return jobs.get(id)?.abort()
  if (!Number.isSafeInteger(id) || jobs.has(id)) return
  if (type === 'pdf.save') return offerPdf(port, data)
  const send = message => port.postMessage({ id, ...message })
  const controller = new AbortController()
  jobs.set(id, controller)
  if (!stream) using.calls++
  try {
    if (type === 'device' && typeof method === 'string' && Object.hasOwn(device, method)) {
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
    if (!stream) using.calls--
    jobs.delete(id)
  }
}

function connect() {
  const { port1, port2 } = new MessageChannel()
  const beforeUnload = event => { if (using.dirty) event.preventDefault() }
  window.addEventListener('beforeunload', beforeUnload)
  const sync = () => port1.postMessage({ type: 'navigation.change', route: readRoute(location) })
  window.addEventListener('popstate', sync)
  window.addEventListener('hashchange', sync)
  const go = (route, replace) => {
    const next = routeURL(route, location.origin, location.search)
    if (location.href === next.href) return
    if (replace) history.replaceState(null, '', next)
    else history.pushState(null, '', next)
    syncAccount()
  }
  port1.onmessage = ({ data }) => {
    if (data.type === 'bridge.close') {
      for (const job of jobs.values()) job.abort()
      link?.stop()
      window.removeEventListener('popstate', sync)
      window.removeEventListener('hashchange', sync)
      window.removeEventListener('beforeunload', beforeUnload)
      port1.close()
    } else if (data.type === 'memory.set') {
      try { memory(data) } catch { /* Storage can be blocked. */ }
    } else if (data.type === 'memory.keep') {
      snapshot(data.value ?? '')
    } else if (data.type === 'navigation.dirty') {
      using.dirty = data.dirty === true
    } else if (data.type === 'navigation.sync') {
      if (data.route !== readRoute(location)) sync()
    } else if (data.type === 'navigation.go' && typeof data.replace === 'boolean') {
      try { go(data.route, data.replace) } catch { sync() }
    } else void handle(port1, data)
  }
  frame.contentWindow.postMessage({ type: 'bridge.initialize', servers: mcp.servers(), savePdf: true, memory: memory(), kept: snapshot() }, '*', [port2])
  // Unsaved edits hold the page where it is.
  if (!account) {
    followSession(port1, route => {
      if (using.dirty) return
      try { go(route, false) } catch { return }
      sync()
    })
  }
}

try {
  await mcp.ready()
  // The app has been loading since before this script ran.
  window.__artifactReady.then(connect)
  watchUpdates()
  if (window.__deviceFeatures && notifications.permission() === 'granted') void enroll(false)
} catch (error) {
  document.body.textContent = error.message
}
