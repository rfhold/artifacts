import { mcp, notifications, registerPush, disconnect, routeURL, readRoute } from './sdk.js'
import { offerPdf } from './save.js'

const frame = document.querySelector('iframe')
const notice = document.querySelector('#account')
const initialNotice = notice?.querySelector('span').textContent
if (notice) notice.querySelector('button').onclick = () => notice.classList.add('compact')
const account = document.querySelector('a[href="/_pwa/sign-in"],a[href="/_pwa/review"]')
function syncAccount() {
  if (!account) return
  account.search = new URLSearchParams({ next: location.pathname + location.search + location.hash }).toString()
}
syncAccount()
window.addEventListener('popstate', syncAccount)
window.addEventListener('hashchange', syncAccount)
const defaultTitle = document.title
window.addEventListener('message', event => {
  if (event.source !== frame.contentWindow || event.origin !== 'null' ||
      event.data?.type !== 'artifact.title' || typeof event.data.title !== 'string') return
  document.title = event.data.title.trim().slice(0, 512) || defaultTitle
})
const url = new URL(location.href)
const buildId = window.__artifactBuild
url.searchParams.set('__build', buildId)
url.searchParams.set('__frame', window.__artifactFrame)
window.__artifactBuild = `${buildId}.${window.__artifactDevice}`
const jobs = new Map()
const device = window.__deviceFeatures ? { ...notifications, subscribe, intent, disconnect } : {}
let reviewing = false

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

function intent(body) {
  if (['list', 'inspect', 'history', 'preview', 'pause', 'cancel', 'disableDelivery'].includes(body?.op)) {
    return request('intents', body)
  }
  if (!['create', 'update', 'resume', 'snooze', 'enableDelivery'].includes(body?.op)) throw Error('Invalid reminder request')
  return review(body, true)
}

function subscribe(rule) { return review(rule, false) }

async function review(rule, reminder) {
  if (reviewing) throw Error('A notification request is already open')
  reviewing = true
  const dialog = document.createElement('dialog')
  try {
    const { challenge, actor, purpose, connection, target, definition } = await request(reminder ? 'intents' : 'proposal', rule)
    if (!challenge) throw Error('This request needs a new review')
    dialog.style.cssText = 'color-scheme:dark;color:#e5edf4;background:#101820;border:1px solid #344653;border-radius:14px;box-sizing:border-box;max-width:min(36rem,92vw);max-height:80vh;overflow:auto;overflow-wrap:anywhere'
    const title = document.createElement('h2')
    title.textContent = reminder ? 'Allow this reminder?' : 'Allow background notifications?'
    const description = document.createElement('p')
    description.textContent = `${location.origin} wants to create or replace a rule for ${actor}. It can display messages even when this app is closed.`
    if (reminder) description.textContent = `${location.origin} requests a reminder for ${actor}. ` +
      (rule.op === 'enableDelivery' ? 'Allow notifications on this device, even when the app is closed.' :
        'The reminder runs when the app is closed. Only devices you enable receive notifications.')
    const details = document.createElement('div')
    const destination = target
      ? { connection, endpoint: target[0], authentication: target[1], scopes: target[2] }
      : { connection: 'Artifacts stores' }
    function describe(parent, fields) {
      for (const [key, value] of Object.entries(fields)) {
        const row = document.createElement('div')
        row.style.cssText = 'margin:8px 0;padding:10px 12px;border-left:3px solid #6dddd0;background:#17232e;color:#e5edf4'
        const name = document.createElement('strong')
        name.textContent = key.replace(/([a-z])([A-Z])/g, '$1 $2')
        name.style.cssText = 'display:block;text-transform:capitalize'
        row.append(name)
        if (value && typeof value === 'object' && Object.keys(value).length) describe(row, value)
        else row.append(String(value ?? 'None').replace(/[\u202a-\u202e\u2066-\u2069]/g, c => `\\u${c.charCodeAt().toString(16)}`) || 'None')
        parent.append(row)
      }
    }
    describe(details, reminder ? { operation: rule.op, snooze: rule.after, purpose, reminder: definition } : { purpose, destination, rule: definition })
    const cancel = document.createElement('button')
    cancel.textContent = 'Cancel'
    cancel.autofocus = true
    cancel.onclick = () => dialog.close()
    const allow = document.createElement('button')
    allow.textContent = reminder ? 'Allow reminder' : 'Allow this rule'
    const buttonStyle = 'font:inherit;padding:10px 14px;margin:4px;border-radius:9px;cursor:pointer;'
    cancel.style.cssText = buttonStyle + 'border:1px solid #657e92;background:#213241;color:#e5edf4'
    allow.style.cssText = buttonStyle + 'border:1px solid #6dddd0;background:#6dddd0;color:#082b28'
    allow.onclick = () => dialog.close('allow')
    dialog.append(title, description, details, cancel, allow)
    document.body.append(dialog)
    const closed = new Promise(resolve => { dialog.onclose = resolve })
    dialog.showModal()
    await closed
    if (dialog.returnValue !== 'allow') throw Error('Notification rule declined')
    if (!reminder) return await notifications.subscribe({ challenge })
    if (rule.op === 'enableDelivery') await registerPush()
    return await request('intents-approve', { challenge })
  } finally {
    dialog.remove()
    reviewing = false
  }
}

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
    const response = await fetch(path, {
      headers: { 'X-Artifact-Device': window.__artifactDevice },
      signal: AbortSignal.timeout(60_000), redirect: 'error',
    })
    if (response.status === 428 && notice && account?.pathname === '/_pwa/review') {
      toast.hidden = true
      if (!notice.dataset.review) {
        notice.dataset.review = 'required'
        notice.querySelector('span').textContent = 'Access needs review'
        notice.classList.remove('compact')
        notice.hidden = false
      }
    } else if ([401, 403].includes(response.status)) location.reload()
    else if (response.ok && notice?.dataset.review) {
      delete notice.dataset.review
      notice.hidden = !initialNotice
      notice.querySelector('span').textContent = initialNotice
      notice.classList.remove('compact')
    }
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
      if (build === buildId || !/^[a-f0-9-]{36}$/.test(build)) return
      if (refreshRequested === true && build === ready && !toast.hidden) return location.reload()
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
  if (type === 'pdf.save') return offerPdf(port, data)
  const send = message => port.postMessage({ id, ...message })
  const controller = new AbortController()
  jobs.set(id, controller)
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
          syncAccount()
        } catch { sync() }
      } else void handle(port1, data)
    }
    frame.contentWindow.postMessage({ type: 'bridge.initialize', servers: mcp.servers(), savePdf: true }, '*', [port2])
  })
  frame.src = url
  watchUpdates()
} catch (error) {
  document.body.textContent = error.message
}
