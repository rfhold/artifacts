import { navigation } from 'shell:navigation'
import { mcp } from 'shell:bridge'
import { KIND_NAMES, issue } from './explorer.js'

export const VIEWS = {
  fleet: 'Fleet', nodes: 'Nodes', workloads: 'Workloads', services: 'Services',
  storage: 'Storage', alerts: 'Alerts',
}
export const WINDOWS = [[15, '15m'], [60, '1h'], [360, '6h'], [1440, '24h']]
export const NODE_BUNDLES = {
  memory: ['memory', 'swap', 'paging_in', 'paging_out', 'memory_pressure', 'oom_kills', 'allocatable_memory', 'requested_memory', 'limited_memory'],
  cpu: ['cpu', 'load', 'cpu_pressure', 'allocatable_cpu', 'requested_cpu', 'limited_cpu'],
  temperature: ['temperature', 'gpu_temperature', 'drive_temperature'],
  disk: ['disk_busy', 'disk_read', 'disk_write', 'disk_read_operations', 'disk_write_operations', 'disk_read_latency', 'disk_write_latency', 'filesystem_free', 'filesystem_inodes_free'],
  network: ['network_receive', 'network_transmit', 'network_receive_errors', 'network_transmit_errors', 'network_receive_drops', 'network_transmit_drops', 'network_link', 'network_speed'],
  pods: ['pod_memory', 'pod_cpu', 'pod_throttle'],
}
export const encode = encodeURIComponent
export const path = (...parts) => '/' + parts.map(encode).join('/')
export const href = (view, ...parts) => view === 'fleet' ? '/' : path(view, ...parts.filter(Boolean))
export const clusterResource = (cluster, ...parts) => path('clusters', cluster, ...parts).slice(1)

export function objectPath(cluster, object) {
  return href('workloads', cluster, object.kind, object.namespace, object.name, object.uid)
}

export function parseRoute(route) {
  try {
    const [pathname, fragment] = route.split('#', 2)
    const parts = pathname.split('/').slice(1).map(decodeURIComponent)
    const [view, first, second, third, fourth, fifth] = parts
    if (!view && parts.length === 1) return { view: 'fleet' }
    if (view === 'alerts' && parts.length <= 2) return { view, episode: first }
    if (view === 'workloads' && parts.length <= 2) return { view, cluster: first }
    if (view === 'workloads' && parts.length === 4 && first && second === 'namespace' && third) {
      return { view, cluster: first, namespace: third }
    }
    if (view === 'workloads' && parts.length >= 5 && parts.length <= 6 &&
        first && KIND_NAMES.includes(second) && third && fourth) {
      return { view, cluster: first, kind: second, namespace: third, name: fourth, uid: fifth }
    }
    if (['nodes', 'services', 'storage'].includes(view) && parts.length <= 3) {
      return { view, cluster: first, id: second,
        filter: !second && fragment?.startsWith('filter=') ? decodeURIComponent(fragment.slice(7)) : undefined }
    }
  } catch { /* Invalid route escapes. */ }
  return { view: 'unknown' }
}

export async function serverReady(signal) {
  await mcp.ready()
  signal?.throwIfAborted()
  if (!mcp.servers().includes('homelab')) throw new Error('Unbound MCP server: homelab')
  return mcp.server('homelab')
}

export async function readStatus(resource, input, signal) {
  const query = input && Object.keys(input).length ? `?input=${encode(JSON.stringify(input))}` : ''
  const uri = `homelab://status/${resource}${query}`
  const server = await serverReady(signal)
  const reply = await server.readResource({ uri }, {
    signal: AbortSignal.any([signal, AbortSignal.timeout(15000)]),
  })
  signal.throwIfAborted()
  const content = reply.contents?.find(item => (!item.uri || item.uri === uri) && typeof item.text === 'string')
  if (!content) throw new Error('Missing status resource content')
  const { result } = JSON.parse(content.text)
  if (result == null || typeof result !== 'object') throw new Error('Missing status result')
  return result
}

export function streamStatus(signal, { update, connection, revoked }) {
  let retry = 0
  let timer
  async function connect() {
    const request = new AbortController()
    const streamSignal = AbortSignal.any([signal, request.signal])
    let watchdog
    const checkSilence = () => {
      clearTimeout(watchdog)
      watchdog = setTimeout(() => request.abort(), 50000)
    }
    try {
      const server = await serverReady(streamSignal)
      checkSilence()
      const frames = server.streamEvents({ name: 'status.changed', arguments: {} }, { signal: streamSignal })
      for await (const { method, params } of frames) {
        if (streamSignal.aborted) return
        checkSilence()
        if (method === 'notifications/events/terminated') {
          const error = params?.error
          if (error) throw new Error(`${error.code ?? ''} ${error.message ?? ''}`)
          break
        }
        if (method === 'notifications/events/active') {
          connection(params?.truncated ? 'Live · history gap' : 'Live')
          update(null, true)
        } else if (method === 'notifications/events/event' && params?.name === 'status.changed') {
          retry = 0
          update(params.truncated || params.data?.gap ? null : params.data, false)
        } else if (method === 'notifications/events/heartbeat') {
          retry = 0
          if (params?.truncated) update(null, false)
        }
      }
    } catch (error) {
      if (signal.aborted) return
      const code = issue(error)
      if (code === 'access' || code === 'unavailable') {
        revoked(code)
        return
      }
    } finally {
      clearTimeout(watchdog)
    }
    if (signal.aborted) return
    connection('Disconnected · last snapshot')
    timer = setTimeout(connect, Math.min(1000 * 2 ** retry, 30000))
    retry = Math.min(retry + 1, 5)
  }
  signal.addEventListener('abort', () => clearTimeout(timer), { once: true })
  connect()
}

export const dataOf = value => value && 'data' in Object(value) ? value.data : value
export const itemsOf = (value, ...keys) => {
  const data = dataOf(value)
  if (Array.isArray(data)) return data
  for (const key of ['items', ...keys]) if (Array.isArray(data?.[key])) return data[key]
  return []
}
export const partial = value => Boolean(value?.truncated || dataOf(value)?.truncated || value?.metadata?.truncated ||
  value?.state === 'partial' || dataOf(value)?.state === 'partial' || value?.coverage === 'partial')
export const nextPage = value => value?.next_cursor ?? value?.next_page_token ?? value?.nextCursor ??
  dataOf(value)?.next_cursor ?? dataOf(value)?.next_page_token ?? value?.metadata?.next_cursor
export const label = value => String(value ?? '').replaceAll('_', ' ')
export const title = value => label(value).replace(/^\w/, char => char.toUpperCase())
export const instant = value => {
  if (value == null || value === '') return null
  const numeric = typeof value === 'number' ? value : Date.parse(value) / 1000
  return Number.isFinite(numeric) ? numeric : null
}
const formatter = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' })
export const time = value => {
  const seconds = instant(value)
  return seconds == null ? 'Unknown time' : formatter.format(seconds * 1000)
}
export function age(value, now) {
  const seconds = instant(value)
  if (seconds == null) return 'Age unknown'
  const minutes = Math.max(0, Math.floor((now - seconds) / 60))
  if (minutes < 1) return '<1 min'
  if (minutes < 60) return `${minutes}m`
  if (minutes < 1440) return `${Math.floor(minutes / 60)}h ${minutes % 60}m`
  return `${Math.floor(minutes / 1440)}d`
}

export function measure(value, unit) {
  if (value == null || (typeof value !== 'number' && typeof value !== 'object')) return '—'
  const number = typeof value === 'object' ? value.value : value
  const suffix = ({ percent: '%', celsius: '°C', seconds: 's', bytes_per_second: 'B/s',
    operations_per_second: 'ops/s', bytes: 'B' })[value.unit ?? unit] ?? value.unit ?? unit
  if (!Number.isFinite(number)) return '—'
  return `${Intl.NumberFormat(undefined, { maximumFractionDigits: 2 }).format(suffix === 'ratio' ? number * 100 : number)}${suffix === 'ratio' || suffix === '%' ? '%' : suffix ? ` ${suffix}` : ''}`
}

export const alertId = alert => alert?.episode ?? alert?.episode_id ?? alert?.id
export const severity = alert => (alert?.severity ?? alert?.labels?.severity ?? 'unknown').toLowerCase()
export const alertName = alert => alert?.rule ?? alert?.labels?.alertname ?? alert?.target?.alertname ?? alert?.name ?? 'Unnamed alert'
export const alertCluster = alert => alert?.cluster ?? alert?.labels?.cluster ?? alert?.target?.cluster ?? ''
export const alertNode = alert => alert?.node ?? alert?.labels?.node ?? alert?.target?.node
export const alertStart = alert => alert?.starts_at ?? alert?.onset ?? alert?.observed_at
export const alertTarget = alert => alert?.target?.name ?? alert?.labels?.pod ?? alertNode(alert) ??
  alert?.labels?.hostname ?? alert?.labels?.instance ?? alert?.labels?.service ?? 'Target unknown'

export function groupedAlerts(alerts) {
  const groups = new Map()
  const rank = { critical: 0, warning: 1, info: 2, unknown: 3 }
  for (const alert of alerts) {
    const target = alertTarget(alert)
    const key = JSON.stringify([alertCluster(alert), alertName(alert), target,
      alert.target?.namespace ?? alert.labels?.namespace ?? '', severity(alert), target === 'Target unknown' ? alertId(alert) : ''])
    if (!groups.has(key)) groups.set(key, [])
    groups.get(key).push(alert)
  }
  const suppressed = alert => Number(alert.silenced || alert.inhibited || (alert.state && alert.state !== 'active'))
  return [...groups.values()]
    .map(group => group.sort((a, b) => (instant(alertStart(a)) ?? Infinity) - (instant(alertStart(b)) ?? Infinity)))
    .sort(([a], [b]) => suppressed(a) - suppressed(b) || (rank[severity(a)] ?? 3) - (rank[severity(b)] ?? 3) ||
      (instant(alertStart(a)) ?? Infinity) - (instant(alertStart(b)) ?? Infinity))
}

export function referenceRoute(ref, cluster) {
  if (!ref || typeof ref !== 'object') return null
  const scope = ref.cluster || cluster
  const kind = String(ref.kind ?? ref.resource_kind ?? '').replace(/([a-z])([A-Z])/g, '$1_$2').toLowerCase()
  if (!scope) return null
  if (kind === 'node' && ref.name) return href('nodes', scope, ref.name)
  if (KIND_NAMES.includes(kind) && ref.namespace && ref.name) {
    return objectPath(scope, { ...ref, kind })
  }
  const id = ref.id ?? ref.traffic_id ?? ref.storage_id
  if (['persistent_volume_claim', 'persistent_volume', 'pvc', 'claim', 'filesystem', 'pool', 'storage',
    'storage_class', 'ceph_cluster', 'ceph_block_pool', 'block_device', 'ceph_pool', 'ceph_osd'].includes(kind) && id) return href('storage', scope, id)
  if (['service', 'ingress', 'http_route', 'gateway', 'endpoint_slice', 'certificate', 'traffic'].includes(kind) && id) return href('services', scope, id)
  return null
}

export function routeLink(route) {
  return route ? navigation.href(route) : undefined
}
