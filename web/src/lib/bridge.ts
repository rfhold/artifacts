import { ConnectError } from '@connectrpc/connect'
import type { LaunchArtifactResponse } from '../gen/artifacts/v1/artifact_pb'
import { bridge, queries } from './persistence'
import { offerPdf } from '../../../shells/bridge/save.mjs'

const cached = new Set([
  'server/discover', 'tools/list', 'resources/list', 'resources/templates/list',
  'resources/read', 'events/list',
])

type Request = {
  type: 'request'
  id: number
  method: string
  alias: string
  paramsJson: string
  stream: boolean
}

export function attachBridge(frame: HTMLIFrameElement, launch: LaunchArtifactResponse, onClose: () => void,
  onDirty?: (dirty: boolean) => void, onRoute?: () => void) {
  const servers = launch.bindings.map(binding => binding.alias)
  const scope = ['bridge', launch.launchId]
  const calls = new Map<number, AbortController>()
  let port: MessagePort | undefined
  let initialized = false
  let generation = 0
  let loaded = false
  const prefix = location.pathname.match(/^\/launch\/[^/]+/)?.[0]
  const search = location.search

  function currentRoute() {
    if (!prefix || location.search !== search ||
        (location.pathname !== prefix && !location.pathname.startsWith(`${prefix}/`))) return
    return (location.pathname.slice(prefix.length) || '/') + location.hash
  }

  function syncRoute() {
    const route = currentRoute()
    if (route) port?.postMessage({ type: 'navigation.change', route })
  }

  function navigate(route: unknown, replace: unknown) {
    const current = currentRoute()
    if (!prefix || !current || typeof route !== 'string' || typeof replace !== 'boolean' ||
        !route.startsWith('/') || route.startsWith('//')) return
    const url = new URL(location.origin + prefix + route)
    if (!url.pathname.startsWith(`${prefix}/`) || url.search ||
        url.pathname.slice(prefix.length) + url.hash !== route || current === route) return
    url.search = search
    if (replace) history.replaceState(null, '', url)
    else history.pushState(null, '', url)
    onRoute?.()
  }

  function onLoad() {
    if (loaded) onClose()
    loaded = true
  }

  function invalidate(alias: string) {
    generation++
    queries.removeQueries({ queryKey: [...scope, alias] })
  }

  async function dispatch({ id, alias, method, paramsJson, stream }: Request) {
    if (!servers.includes(alias) || typeof method !== 'string' ||
        typeof paramsJson !== 'string' || typeof stream !== 'boolean') {
      port?.postMessage({ type: 'error', id, message: 'Invalid request or unbound server' })
      return
    }
    const target = { route: { case: 'binding' as const, value: { launchId: launch.launchId, alias } } }
    const input = { target, method, paramsJson }
    const controller = new AbortController()
    const { signal } = controller
    calls.set(id, controller)
    try {
      if (stream) {
        for await (const event of bridge.watch(input, { signal })) {
          if (signal.aborted) return
          invalidate(alias)
          port?.postMessage({ type: 'notification', id, method: event.method, paramsJson: event.paramsJson })
        }
        if (!signal.aborted) port?.postMessage({ type: 'complete', id })
        return
      }

      // Cache only completed reads so each in-flight call can be canceled independently.
      const key = [...scope, alias, method, paramsJson]
      const cacheable = cached.has(method) &&
        (method !== 'resources/read' || !JSON.parse(paramsJson)?.uri?.startsWith('skill://'))
      const entry = cacheable && queries.getQueryState<string>(key)
      let resultJson = entry && Date.now() - entry.dataUpdatedAt < 5000 ? entry.data : undefined
      if (resultJson === undefined) {
        const before = generation
        resultJson = (await bridge.pass(input, { signal })).resultJson
        if (signal.aborted) return
        if (cacheable && before === generation) queries.setQueryData(key, resultJson)
      }
      port?.postMessage({ type: 'result', id, resultJson })
    } catch (error) {
      if (!signal.aborted) {
        const message = error instanceof ConnectError ? error.rawMessage : 'Bridge request failed'
        port?.postMessage({ type: 'error', id, message })
      }
    } finally {
      if (method === 'tools/call') invalidate(alias)
      if (calls.get(id) === controller) calls.delete(id)
    }
  }

  function receive({ data }: MessageEvent) {
    if (data?.type === 'bridge.close') return onClose()
    if (data?.type === 'bridge.initialized') initialized = true
    if (!initialized) return
    if (data?.type === 'navigation.dirty') return onDirty?.(data.dirty === true)
    if (data?.type === 'navigation.sync' && data.route !== currentRoute()) return syncRoute()
    if (data?.type === 'navigation.go') return navigate(data.route, data.replace)
    if (!Number.isSafeInteger(data?.id)) return
    if (data.type === 'pdf.save' && port && !calls.has(data.id)) return offerPdf(port, data)
    if (data.type === 'cancel') calls.get(data.id)?.abort()
    if (data.type === 'request' && !calls.has(data.id)) void dispatch(data)
  }

  function handshake(event: MessageEvent) {
    const child = frame.contentWindow
    if (!child || event.source !== child || event.origin !== 'null' || event.data?.type !== 'bridge.ready') return
    window.removeEventListener('message', handshake)
    const channel = new MessageChannel()
    port = channel.port1
    port.onmessage = receive
    port.onmessageerror = onClose
    // Opaque sandbox origins require '*'; only the launch frame receives the port.
    child.postMessage({ type: 'bridge.initialize', servers, savePdf: true }, '*', [channel.port2])
  }

  window.addEventListener('message', handshake)
  window.addEventListener('popstate', syncRoute)
  window.addEventListener('hashchange', syncRoute)
  frame.addEventListener('load', onLoad)
  return () => {
    frame.removeEventListener('load', onLoad)
    window.removeEventListener('message', handshake)
    window.removeEventListener('popstate', syncRoute)
    window.removeEventListener('hashchange', syncRoute)
    port?.postMessage({ type: 'bridge.close' })
    port?.close()
    for (const call of calls.values()) call.abort()
    queries.removeQueries({ queryKey: scope })
  }
}
