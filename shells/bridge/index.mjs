let port
let canSavePdf = false
let connecting
let aliases = []
let closed
let sequence = 0
let onRoute
const pending = new Map()
let memory = {}
let snapshot = null
let linked = null
const followers = new Set()

export function setDirty(dirty) {
  if (window.parent !== window) {
    ready().then(() => port.postMessage({ type: 'navigation.dirty', dirty: !!dirty })).catch(() => {})
  }
}

// Small per-browser preferences, such as the last view. Apps run on an opaque origin without storage.
export async function recall(key) {
  await ready()
  return memory[key]
}
export function remember(key, value) {
  memory[key] = String(value)
  ready().then(() => port?.postMessage({ type: 'memory.set', key, value: memory[key] })).catch(() => {})
}

// The last data the app showed, so the next open starts with it instead of an empty page.
// It belongs to this build and this browser's session. Show it as old until live data arrives.
export async function kept() {
  await ready()
  try { return JSON.parse(snapshot) ?? undefined } catch { return undefined }
}
export function keep(value) {
  const text = JSON.stringify(value)
  if (text === snapshot) return
  snapshot = text
  ready().then(() => port?.postMessage({ type: 'memory.keep', value: text })).catch(() => {})
}

export function connectNavigation(route, change) {
  onRoute = change
  const connected = ready()
  let moved = false
  connected.then(() => {
    if (!moved) port.postMessage({ type: 'navigation.sync', route })
  }).catch(() => {})
  return (next, replace) => {
    moved = true
    connected.then(() => port.postMessage({ type: 'navigation.go', route: next, replace })).catch(() => {})
  }
}

export function routeURL(route, base, search) {
  if (typeof route !== 'string' || !route.startsWith('/') || route.startsWith('//') ||
      /[?\\]|\/(?:\.|%2e){1,2}(?:\/|$)/i.test(route.split('#', 1)[0]) ||
      /[\t\r\n]/.test(route)) throw Error('Invalid artifact route')
  const url = new URL(base + route)
  if (!url.href.startsWith(base + '/')) throw Error('Invalid artifact route')
  if (base === url.origin && (/^\/(?:builds|assets|_pwa|manifest\.webmanifest|index\.html)(?:\/|$)/.test(url.pathname) || url.pathname.includes('%25'))) {
    url.hash = 'route=' + encodeURIComponent(url.pathname + url.hash)
    url.pathname = '/'
  }
  url.search = search
  return url
}

export function readRoute(url, prefix = '') {
  if (!prefix && url.pathname === '/' && url.hash.startsWith('#route=')) {
    try {
      const route = decodeURIComponent(url.hash.slice(7))
      if (routeURL(route, url.origin, '').hash === url.hash) return route
    } catch { /* Ordinary fragment. */ }
  }
  return (url.pathname.slice(prefix.length) || '/') + url.hash
}

export function standalone() {
  return window.__artifactsPwa === true && (window.parent === window || window.origin === 'null')
}
function broker() { return standalone() && window.parent === window }
export async function savePdf(bytes, name) {
  if (!navigator.userActivation.isActive || window.parent === window) throw Error('Click Save PDF in the app.')
  await ready()
  if (!canSavePdf) throw Error('Reload the app to enable PDF downloads.')
  return new Promise((resolve, reject) => {
    const id = ++sequence
    const done = () => pending.delete(id)
    pending.set(id, {
      finish(value) { done(); resolve(value) },
      fail(error) { done(); reject(error) },
    })
    try { port.postMessage({ type: 'pdf.save', id, bytes, name }) }
    catch (error) { done(); reject(error) }
  })
}
function viaHost(method, ...args) {
  return new Promise((resolve, reject) => {
    const id = ++sequence
    pending.set(id, {
      finish(value) { pending.delete(id); resolve(value) },
      fail(error) { pending.delete(id); reject(error) },
    })
    ready().then(() => port.postMessage({ type: 'device', id, method, args }))
      .catch(error => pending.get(id)?.fail(error))
  })
}

// The agent session this app's editor linked to it. The state is null wherever messages cannot be sent:
// for visitors, in previews and until the page has connected.
export const session = {
  current: () => linked,
  subscribe(listener) {
    followers.add(listener)
    listener(linked)
    ready().catch(() => {})
    return () => { followers.delete(listener) }
  },
  async send({ text, about } = {}) {
    if (!linked) throw Error('Open the app at its own address and sign in to send this')
    return viaHost('session.send', { text, about })
  },
}

async function post(route, body = {}, signal) {
  if (!broker()) throw new Error('Open the installed app to use this feature')
  const response = await fetch(`/_pwa/${route}`, {
    method: 'POST', headers: {
      'Content-Type': 'application/json', 'X-Artifact-Build': window.__artifactBuild,
    },
    credentials: 'same-origin', redirect: 'error', body: JSON.stringify(body), signal,
  })
  if (!response.ok) {
    const { error } = await response.json().catch(() => ({}))
    throw new Error(error || `Request failed (${response.status})`)
  }
  return response
}

async function json(route, body, signal) {
  const response = await post(route, body, signal)
  const text = await response.text()
  const data = text ? JSON.parse(text) : {}
  if (data.error) throw new Error(data.error)
  return data
}

async function requestStandalone(body, signal, notify) {
  if (!notify) return decode((await json('call', body, signal)).resultJson)
  const response = await post('stream', body, signal)
  let buffer = ''
  function line(text) {
    if (!text.trim()) return
    const message = JSON.parse(text)
    if (message.error) throw new Error(message.error)
    notify({ method: message.method, params: decode(message.paramsJson) })
  }
  for await (const chunk of response.body.pipeThrough(new TextDecoderStream())) {
    const lines = (buffer + chunk).split('\n')
    buffer = lines.pop()
    for (const text of lines) line(text)
  }
  line(buffer)
}

function close() {
  closed = new Error('Artifact launch closed')
  aliases = []
  port?.close()
  for (const call of pending.values()) call.fail(closed)
}

function ready() {
  if (closed) return Promise.reject(closed)
  if (broker()) {
    // The page names its servers. Older pages ask.
    const named = window.__artifactServers
    return connecting ??= (named ? Promise.resolve({ servers: named }) : json('session')).then(({ servers }) => {
      aliases = servers
      if (window.__installable !== false && navigator.serviceWorker) registerWorker().catch(() => {})
    })
  }
  if (window.parent === window || !document.referrer) {
    return Promise.reject(new Error('Open the promoted URL or launch this version from Configuration to use MCP'))
  }
  return connecting ??= new Promise((resolve, reject) => {
    const origin = new URL(document.referrer).origin
    const timeout = setTimeout(() => {
      window.removeEventListener('message', initialize)
      reject(new Error('Artifact bridge initialization timed out'))
    }, 15000)
    function initialize(event) {
      if (event.source !== window.parent || event.origin !== origin ||
          event.data?.type !== 'bridge.initialize' || event.ports.length !== 1 ||
          !Array.isArray(event.data.servers)) return
      window.removeEventListener('message', initialize)
      clearTimeout(timeout)
      aliases = event.data.servers
      canSavePdf = event.data.savePdf === true
      memory = event.data.memory ?? {}
      snapshot = event.data.kept ?? null
      port = event.ports[0]
      port.onmessage = receive
      port.onmessageerror = close
      window.addEventListener('pagehide', () => {
        port.postMessage({ type: 'bridge.close' })
        close()
      }, { once: true })
      port.postMessage({ type: 'bridge.initialized' })
      resolve()
    }
    window.addEventListener('message', initialize)
    window.parent.postMessage({ type: 'bridge.ready' }, origin)
  })
}

// Leave ordinary numbers native. Unsafe integral tokens round-trip as bigint.
function decode(json) {
  return JSON.parse(json, (_, value, context) => {
    if (typeof value !== 'number' || Number.isSafeInteger(value)) return value
    if (!context && Number.isInteger(value)) throw new Error('Lossless JSON requires a newer browser')
    return context && /^-?\d+$/.test(context.source) ? BigInt(context.source) : value
  })
}

function receive({ data }) {
  if (data.type === 'bridge.close') return close()
  if (data.type === 'navigation.change') return onRoute?.(data.route)
  if (data.type === 'session.change') {
    linked = data.state
    for (const listener of followers) listener(linked)
    return
  }
  const call = pending.get(data.id)
  if (!call) return
  try {
    switch (data.type) {
      case 'error': return call.fail(new Error(data.message))
      case 'result': return call.finish(decode(data.resultJson))
      case 'complete': return call.finish()
      case 'notification':
        call.notify({ method: data.method, params: decode(data.paramsJson) })
    }
  } catch (error) {
    call.cancel(error)
  }
}

function start(alias, method, params = {}, { signal } = {}, resolve, reject, notify) {
  const id = ++sequence
  let abortRequest
  function settle(callback, value) {
    if (!pending.delete(id)) return
    signal?.removeEventListener('abort', abort)
    callback(value)
  }
  function cancel(reason) {
    if (pending.has(id)) abortRequest?.()
    settle(reject, reason)
  }
  const abort = () => cancel(signal.reason)
  const fail = error => settle(reject, error)
  pending.set(id, { finish: value => settle(resolve, value), fail, cancel, notify })
  if (signal?.aborted) abort()
  else {
    signal?.addEventListener('abort', abort)
    ready().then(() => {
      if (!pending.has(id)) return
      if (!aliases.includes(alias)) throw new Error(`Unbound MCP server: ${alias}`)
      const paramsJson = JSON.stringify(params, (_, value) =>
        typeof value === 'bigint' ? JSON.rawJSON(String(value)) : value)
      if (broker()) {
        const controller = new AbortController()
        abortRequest = () => controller.abort()
        return requestStandalone({ alias, method, paramsJson }, controller.signal, notify)
          .then(value => settle(resolve, value))
      }
      port.postMessage({ type: 'request', id, alias, method, paramsJson, stream: !!notify })
      abortRequest = () => port.postMessage({ type: 'cancel', id })
    }).catch(fail)
  }
  return cancel
}

function server(alias) {
  const request = (method, params, options) => new Promise((resolve, reject) =>
    start(alias, method, params, options, resolve, reject))
  function stream(method, params, options) {
    let cancel
    return new ReadableStream({
      start(controller) {
        cancel = start(alias, method, params, options, () => controller.close(),
          error => controller.error(error), message => controller.enqueue(message))
      },
      cancel(reason) { cancel(reason) },
    })
  }
  return {
    request, stream,
    discover: options => request('server/discover', {}, options),
    listTools: (params, options) => request('tools/list', params, options),
    callTool: (params, options) => request('tools/call', params, options),
    listResources: (params, options) => request('resources/list', params, options),
    listResourceTemplates: (params, options) => request('resources/templates/list', params, options),
    readResource: (params, options) => request('resources/read', params, options),
    listPrompts: (params, options) => request('prompts/list', params, options),
    getPrompt: (params, options) => request('prompts/get', params, options),
    listSkills: (params, options) => request('skills/list', params, options),
    getSkill: (params, options) => request('skills/get', params, options),
    listEvents: (params, options) => request('events/list', params, options),
    listen: (params, options) => stream('subscriptions/listen', params, options),
    streamEvents: (params, options) => stream('events/stream', params, options),
  }
}

export const mcp = { ready, servers: () => [...aliases], server }

let worker
function registerWorker() {
  return worker ??= navigator.serviceWorker.register('/_pwa/worker.js', { scope: '/' })
    .catch(error => {
      worker = undefined
      throw error
    })
}

function permission() {
  return standalone() && navigator.serviceWorker && window.PushManager && window.Notification
    ? window.Notification.permission : 'unsupported'
}

export async function registerPush() {
  if (!broker() || permission() !== 'granted') throw new Error('Allow notifications before subscribing')
  await ready()
  await registerWorker()
  const { pushManager } = await navigator.serviceWorker.ready
  const { key } = await json('key')
  const bytes = atob(key.replaceAll('-', '+').replaceAll('_', '/'))
  const subscription = await pushManager.subscribe({
    userVisibleOnly: true, applicationServerKey: Uint8Array.from(bytes, c => c.charCodeAt(0)),
  })
  await post('register', subscription.toJSON())
}

async function intent(op, options = {}) {
  if (!standalone() || broker()) throw new Error('Open the installed app to use reminders')
  return viaHost('intent', { op, ...options })
}

export const intents = {
  list: () => intent('list'),
  inspect: id => intent('inspect', { id }),
  history: id => intent('history', { id }),
  preview: definition => intent('preview', { definition }),
  create: definition => intent('create', { definition }),
  update: (definition, revision) => intent('update', { definition, revision }),
  pause: (id, revision) => intent('pause', { id, revision }),
  resume: (id, revision) => intent('resume', { id, revision }),
  snooze: (id, after, revision) => intent('snooze', { id, after, revision }),
  cancel: (id, revision) => intent('cancel', { id, revision }),
  enableDelivery: (id, revision) => intent('enableDelivery', { id, revision }),
  disableDelivery: (id, revision) => intent('disableDelivery', { id, revision }),
}

export const notifications = {
  permission: () => standalone() && !broker() ? viaHost('permission') : permission(),
  async requestPermission() {
    if (standalone() && !broker()) return viaHost('requestPermission')
    if (permission() === 'unsupported') throw new Error('Notifications are unavailable in this browser')
    return window.Notification.requestPermission()
  },
  async subscribe(rule) {
    if (standalone() && !broker()) return viaHost('subscribe', rule)
    await registerPush()
    await post('subscribe', rule)
  },
  async listSubscriptions() {
    if (standalone() && !broker()) return viaHost('listSubscriptions')
    return (await json('list')).rules
  },
  async unsubscribe(id) {
    if (standalone() && !broker()) return viaHost('unsubscribe', id)
    if (typeof id !== 'string' || !id) throw new Error('A rule id is required')
    await post('unsubscribe', { id })
  },
  async unsubscribeAll() {
    if (standalone() && !broker()) return viaHost('unsubscribeAll')
    await post('unsubscribe')
  },
}

export async function disconnect() {
  if (standalone() && !broker()) {
    await viaHost('disconnect')
    return close()
  }
  await post('disconnect')
  for (const call of pending.values()) call.cancel(new Error('Device disconnected'))
  close()
}
