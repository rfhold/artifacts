import { ConnectError } from '@connectrpc/connect'
import type { LaunchArtifactResponse } from '../gen/artifacts/v1/artifact_pb'
import { bridge, queries } from './persistence'

const cached = new Set([
  'server/discover', 'tools/list', 'resources/list', 'resources/templates/list',
  'resources/read', 'events/list', 'prompts/list',
])

type Request = {
  type: 'request'
  id: number
  method: string
  alias: string
  paramsJson: string
  stream: boolean
}

export function attachBridge(frame: HTMLIFrameElement, launch: LaunchArtifactResponse, onClose: () => void) {
  const origin = new URL(launch.iframeUrl).origin
  const servers = launch.bindings.map(binding => binding.alias)
  const scope = ['bridge', launch.launchId]
  const calls = new Map<number, AbortController>()
  let port: MessagePort | undefined
  let initialized = false
  let generation = 0
  let loaded = false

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
      const entry = cached.has(method) && queries.getQueryState<string>(key)
      let resultJson = entry && Date.now() - entry.dataUpdatedAt < 5000 ? entry.data : undefined
      if (resultJson === undefined) {
        const before = generation
        resultJson = (await bridge.pass(input, { signal })).resultJson
        if (signal.aborted) return
        if (cached.has(method) && before === generation) queries.setQueryData(key, resultJson)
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
    if (!initialized || !Number.isSafeInteger(data?.id)) return
    if (data.type === 'cancel') calls.get(data.id)?.abort()
    if (data.type === 'request' && !calls.has(data.id)) void dispatch(data)
  }

  function handshake(event: MessageEvent) {
    const child = frame.contentWindow
    if (!child || event.source !== child || event.origin !== origin || event.data?.type !== 'bridge.ready') return
    window.removeEventListener('message', handshake)
    const channel = new MessageChannel()
    port = channel.port1
    port.onmessage = receive
    port.onmessageerror = onClose
    child.postMessage({ type: 'bridge.initialize', servers }, origin, [channel.port2])
  }

  window.addEventListener('message', handshake)
  frame.addEventListener('load', onLoad)
  return () => {
    frame.removeEventListener('load', onLoad)
    window.removeEventListener('message', handshake)
    port?.postMessage({ type: 'bridge.close' })
    port?.close()
    for (const call of calls.values()) call.abort()
    queries.removeQueries({ queryKey: scope })
  }
}
