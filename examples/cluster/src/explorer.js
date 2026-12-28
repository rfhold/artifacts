export const CLUSTERS_URI = 'homelab://kubernetes/clusters'
const EVENT = 'kubernetes.resource.changed'
const NOTIFICATION = 'notifications/events/'
const LIST_INPUT = `?input=${encodeURIComponent(JSON.stringify({ limit: 100 }))}`

export const KINDS = {
  deployment: ['Deployment', 'Deployments'],
  replica_set: ['ReplicaSet', 'ReplicaSets'],
  stateful_set: ['StatefulSet', 'StatefulSets'],
  daemon_set: ['DaemonSet', 'DaemonSets'],
  job: ['Job', 'Jobs'],
  cron_job: ['CronJob', 'CronJobs'],
  pod: ['Pod', 'Pods'],
}
export const KIND_NAMES = Object.keys(KINDS)
export const kindLabel = kind => KINDS[kind]?.[0] ?? kind
export const objectKey = object => `${object.namespace}/${object.kind}/${object.name}/${object.uid ?? ''}`
export const ALL_NAMESPACES = '*'

export function issue(error) {
  const message = error?.message ?? ''
  if (/missing.*(?:connection|grant)|unbound mcp server|launch this version from configuration/i.test(message)) return 'unavailable'
  if (/\b(401|403|unauthenticated|forbidden)\b|denied|unauthorized|not authorized|authoriz.*(?:again|first|required)|authenticated status read required|operator grant|insufficient scope|artifact launch closed|session.*expired/i.test(message)) {
    return 'access'
  }
  if (/not[_ ]found|unknown status resource|is not available|unsupported resource/i.test(message)) return 'missing'
  return 'failed'
}

export function issueText(code, subject) {
  if (code === 'access') return 'The Homelab MCP server denied access. Review the connection authorization in Artifacts.'
  if (code === 'unavailable') return 'This launch has no Homelab MCP connection. Open the artifact from Artifacts Configuration.'
  if (code === 'missing') return `${subject} no longer exists or is unavailable.`
  return `Could not read ${subject}. Try Refresh.`
}

async function read(server, uri, signal) {
  let response
  for (const delay of [150, 300, 600, 1200, 0]) {
    signal.throwIfAborted()
    try {
      response = await server.readResource({ uri }, {
        signal: AbortSignal.any([signal, AbortSignal.timeout(15000)]),
      })
      break
    } catch (error) {
      if (!delay || signal.aborted || !/MCP request failed \(-32603\)/.test(error.message)) throw error
      await new Promise(resolve => setTimeout(resolve, delay))
    }
  }
  const content = response.contents?.find(item => item.mimeType === 'application/json' && typeof item.text === 'string')
  if (!content) throw new Error('Missing JSON resource content')
  const { result } = JSON.parse(content.text)
  if (!result || typeof result !== 'object') throw new Error('Invalid resource result')
  return result
}

function listResult(result, key) {
  if (!Array.isArray(result[key])) throw new Error('Invalid resource list')
  return { items: result[key], truncated: Boolean(result.metadata?.truncated) }
}

export async function readClusters(server, signal) {
  return listResult(await read(server, CLUSTERS_URI, signal), 'clusters')
}

export async function readNamespaces(server, cluster, signal) {
  const uri = `${CLUSTERS_URI}/${encodeURIComponent(cluster)}/namespaces`
  return listResult(await read(server, uri + LIST_INPUT, signal), 'items')
}

export function observeNamespace(server, { cluster, namespace }, view) {
  const controller = new AbortController()
  const { signal } = controller
  const all = namespace === ALL_NAMESPACES
  const clusterUri = `${CLUSTERS_URI}/${encodeURIComponent(cluster)}`
  const base = name => `${CLUSTERS_URI}/${encodeURIComponent(cluster)}/namespaces/${encodeURIComponent(name)}/workloads`
  const kinds = ['pod', ...KIND_NAMES.filter(kind => kind !== 'pod')]
  const pending = new Set()
  let selected
  let detailDirty = false
  let detailController
  let readTimer
  let readBusy = false
  let epoch = 0
  let cursor
  let reconnectTimer
  let streamController
  let retry = 0
  let stopped = false
  let watchUnavailable = false

  function queue(requested = kinds, detail = true, delay = 180) {
    for (const kind of requested) pending.add(kind)
    if (detail && selected) detailDirty = true
    scheduleRead(delay)
  }

  function scheduleRead(delay) {
    if (signal.aborted || readBusy || (!pending.size && !detailDirty)) return
    if (readTimer && delay) return
    clearTimeout(readTimer)
    readTimer = setTimeout(loadNext, delay)
  }

  async function loadNext() {
    readTimer = undefined
    if (signal.aborted || (!pending.size && !detailDirty)) return
    readBusy = true
    try {
      if (detailDirty) await loadDetail()
      else await loadList(pending.values().next().value)
    } finally {
      readBusy = false
      scheduleRead(0)
    }
  }

  async function loadList(kind) {
    pending.delete(kind)
    const revision = epoch
    const uri = `${all ? `${clusterUri}/workloads` : base(namespace)}/${encodeURIComponent(kind)}`
    try {
      const page = listResult(await read(server, all ? uri : uri + LIST_INPUT, signal), 'items')
      if (!signal.aborted && revision === epoch) view.list(kind, page)
    } catch (error) {
      if (!signal.aborted && revision === epoch) view.list(kind, { error: issue(error) })
    }
  }

  async function loadDetail() {
    detailDirty = false
    const { kind, name, uid, namespace: scope } = selected
    const request = new AbortController()
    detailController = request
    const detailSignal = AbortSignal.any([signal, request.signal])
    const url = `${base(scope)}/${encodeURIComponent(kind)}/${encodeURIComponent(name)}`
    try {
      const resource = await read(server, url, detailSignal)
      if (!detailSignal.aborted) {
        if (resource.kind !== kind || resource.name !== name || resource.namespace !== scope) {
          throw new Error('Unexpected resource identity')
        }
        view.detail(uid && resource.uid !== uid ? { error: 'replaced' } : { resource })
      }
    } catch (error) {
      if (!detailSignal.aborted) view.detail({ error: issue(error) })
    } finally {
      detailController = undefined
    }
  }

  async function connect() {
    reconnectTimer = undefined
    if (signal.aborted) return
    const streamRequest = new AbortController()
    streamController = streamRequest
    const streamSignal = AbortSignal.any([signal, streamRequest.signal])
    const resume = cursor
    let active = false
    let silenceTimer
    let reset = false
    let streamError = 'failed'
    const snapshotTimer = setTimeout(() => queue(kinds, true, 0), 2500)
    const checkSilence = delay => {
      clearTimeout(silenceTimer)
      silenceTimer = setTimeout(() => streamRequest.abort(), delay)
    }
    checkSilence(20000)
    view.connection(watchUnavailable ? 'degraded' : retry ? 'reconnecting' : 'connecting')
    try {
      const frames = server.streamEvents({
        name: EVENT,
        arguments: { cluster, namespace, kinds },
        ...(resume ? { cursor: resume } : {}),
      }, { signal: streamSignal })
      for await (const { method, params } of frames) {
        if (streamSignal.aborted) break
        checkSilence(75000)
        switch (method) {
          case `${NOTIFICATION}active`:
            active = true
            watchUnavailable = false
            clearTimeout(snapshotTimer)
            if (params.truncated || !resume) cursor = params.cursor ?? undefined
            ++epoch
            detailController?.abort()
            view.connection(params.truncated ? 'resynced' : 'live')
            pending.clear()
            queue(kinds, true, 0)
            break
          case `${NOTIFICATION}heartbeat`:
            if (!active) break
            retry = 0
            cursor = params.cursor ?? cursor
            break
          case `${NOTIFICATION}event`: {
            if (!active || params.name !== EVENT) break
            const change = params.data
            if (!change?.namespace || (!all && change.namespace !== namespace) || !kinds.includes(change.kind)) break
            retry = 0
            cursor = params.cursor ?? cursor
            const refreshDetail = selected?.kind === change.kind && selected?.name === change.name
              && selected.namespace === change.namespace
            queue([change.kind], refreshDetail)
            view.connection('live')
            break
          }
          case `${NOTIFICATION}error`:
            view.connection('degraded')
            queue()
            break
          case `${NOTIFICATION}terminated`:
            reset = params.error?.data?.truncated === true
            watchUnavailable ||= params.error?.code === -32021
            streamError = issue(params.error)
            break
        }
        if (method === `${NOTIFICATION}terminated`) break
      }
    } catch (error) {
      streamError = issue(error)
    } finally {
      clearTimeout(snapshotTimer)
      clearTimeout(silenceTimer)
    }
    if (signal.aborted) return
    if (!active) queue(kinds, true, 0)
    if (streamError === 'access' || streamError === 'unavailable') {
      stopped = true
      view.connection(streamError)
      return
    }
    if (reset) {
      cursor = undefined
      ++epoch
      detailController?.abort()
      queue(kinds, true, 0)
    }
    view.connection(reset ? 'reset' : watchUnavailable ? 'degraded' : 'disconnected')
    const delay = Math.min(1000 * 2 ** retry, 30000)
    retry = Math.min(retry + 1, 5)
    reconnectTimer = setTimeout(connect, delay)
  }

  connect()
  return {
    refresh() {
      queue(kinds, true, 0)
      if (stopped || reconnectTimer) {
        clearTimeout(reconnectTimer)
        reconnectTimer = undefined
        stopped = false
        connect()
      }
    },
    select(object) {
      detailController?.abort()
      selected = object
      detailDirty = Boolean(object)
      scheduleRead(0)
    },
    stop() {
      controller.abort()
      streamController?.abort()
      clearTimeout(readTimer)
      clearTimeout(reconnectTimer)
    },
  }
}

export function relationships(resources, selected) {
  const byUid = new Map(resources.filter(item => item.uid).map(item => [item.uid, item]))
  const byOwner = new Map()
  for (const item of resources) {
    for (const owner of item.owner_references ?? []) {
      if (!owner.uid) continue
      if (!byOwner.has(owner.uid)) byOwner.set(owner.uid, [])
      byOwner.get(owner.uid).push(item)
    }
  }
  const owners = (selected.owner_references ?? []).map(reference => ({
    reference,
    resource: reference.uid ? byUid.get(reference.uid) : undefined,
  }))
  const children = selected.uid ? byOwner.get(selected.uid) ?? [] : []
  const seen = new Set([selected.uid])
  const pods = []
  const queue = [...children]
  for (let index = 0; index < queue.length; index++) {
    const child = queue[index]
    if (!child.uid || seen.has(child.uid)) continue
    seen.add(child.uid)
    if (child.kind === 'pod') pods.push(child)
    else queue.push(...(byOwner.get(child.uid) ?? []))
  }
  return { owners, children, pods }
}
