import { keep, kept, mcp } from 'shell:bridge'
import { causes, owner, silences, trouble } from './causes.js'
import { cap } from './words.js'

export const POINTS = 96
const STEP = 9e5
const REAL = 'fstype!~"tmpfs|devtmpfs|overlay|squashfs|ramfs|vfat|rootfs"'
export const QUERIES = {
  memory: '100 * (1 - max by (cluster, instance) (node_memory_MemAvailable_bytes) / max by (cluster, instance) (node_memory_MemTotal_bytes))',
  cpu: '100 * (1 - avg by (cluster, instance) (rate(node_cpu_seconds_total{mode="idle"}[5m])))',
  swap: '100 * (1 - max by (cluster, instance) (node_memory_SwapFree_bytes) / (max by (cluster, instance) (node_memory_SwapTotal_bytes) > 0))',
  disks: `100 * (1 - max by (cluster, instance, mountpoint, fstype) (node_filesystem_avail_bytes{${REAL}}) / (max by (cluster, instance, mountpoint, fstype) (node_filesystem_size_bytes{${REAL}}) > 0)) > 50`,
  busy: '100 * max by (cluster, instance, device) (rate(node_disk_io_time_seconds_total{device!~"(nbd|dm-|loop|rbd|zram).*"}[5m])) > 20',
  health: 'max by (cluster, k8s_cluster_name, name, severity) (ceph_health_detail) == 1',
  ceph: 'max by (cluster, k8s_cluster_name) (ceph_cluster_total_used_bytes / ceph_cluster_total_bytes)',
  osds: 'max by (cluster, k8s_cluster_name, ceph_daemon) (ceph_osd_up)',
}
// Only what the views use. The whole list is half a megabyte.
const PODS = '[.items[]|{ns:.namespace,name,uid,status,node:.details.node,created:.created_at,owner:((.owner_references//[])[0]//{}|[.kind,.name]),c:[((.container_statuses//{}).items//[])[]|[.name,.state,.reason,.ready,.restart_count]]}]'
const RESTART = 18e4

export function createStore() {
  const life = new AbortController(), subs = new Set(), nodes = new Map(), pods = new Map(), readings = {}
  const naps = new Map(), restarts = new Map(), failed = new Set(), due = {}
  let alerts = [], ends = new Map(), clusters, waiting, live, timer
  const s = {
    // While `old` is set, the page shows how things were then and changes nothing.
    ready: false, old: 0, nodes: [], bad: [], causes: [], focus: null,
    toast: () => {}, status: () => {},
    on(f) { subs.add(f); return () => subs.delete(f) },
    emit: () => subs.forEach(f => f()),
    pods: () => [...pods.values()],
    restarting: w => !!w && restarts.get(id(w)) > Date.now(),
    restart(w) {
      if (s.old) return s.toast('Still connecting')
      restarts.set(id(w), Date.now() + RESTART)
      later(`Restarting ${w.name}`, async () => {
        try {
          await call('kubernetes.workload_restart', w)
          soon(4000, 'pods')
        } catch (error) {
          restarts.delete(id(w))
          derive()
          s.toast(`${w.name} did not restart. ${plain(error)}`)
        }
      }, () => { restarts.delete(id(w)); derive() })
      derive()
    },
    /* Grafana cannot be asked to end a silence early, so nothing is sent until Undo has gone. */
    snooze(cause, hours, text) {
      if (s.old) return s.toast('Still connecting')
      const was = naps.get(cause.key), until = Date.now() + hours * 36e5
      if (was?.sent || !was && cause.until > Date.now()) if (until < cause.until) return s.toast(`This ends by itself in ${text(cause.until)}`)
      if (!hours) return drop(cause.key)
      naps.set(cause.key, { until, sent: was?.sent, trust: Infinity })
      later(`Snoozed for ${text(until)}`, async () => {
        const mine = { until, sent: true, trust: Date.now() + 12e4 }
        naps.set(cause.key, mine)
        try {
          for (const matchers of silences(cause)) await call('grafana.silence.create', { matchers, duration_seconds: Math.round(hours * 3600), comment: `Snoozed in Cluster: ${cause.title}`.slice(0, 200) })
          soon(3000, 'alerts')
        } catch (error) {
          if (naps.get(cause.key) === mine) naps.delete(cause.key)
          derive()
          s.toast(`That did not snooze. ${plain(error)}`)
        }
      }, () => { if (was) naps.set(cause.key, was); else naps.delete(cause.key); derive() })
      derive()
    },
    logs: (pod, container, instance) => read(`homelab://status/clusters/${encodeURIComponent(pod.cluster)}/pods/${encodeURIComponent(pod.ns)}/${encodeURIComponent(pod.name)}/logs?input=${encodeURIComponent(JSON.stringify({ pod_uid: pod.uid, container, instance, tail_lines: 200, max_bytes: 32768 }))}`)
      .then(({ result }) => (result.data ?? result).text ?? ''),
    start, close: () => { flush(); life.abort() },
  }
  const id = w => `${w.cluster}/${w.namespace}/${w.name}`
  const drop = key => { if (waiting) undo(); naps.delete(key); derive() }

  /* One action waits while its Undo is on screen. A second one, or leaving, sends the first. */
  function later(text, act, back) {
    flush()
    waiting = { act, back, timer: setTimeout(flush, 5000) }
    const mine = waiting
    s.toast(text, () => { if (waiting === mine) undo() })
  }
  function flush() {
    if (!waiting) return
    clearTimeout(waiting.timer)
    const { act } = waiting
    waiting = undefined
    void act()
  }
  function undo() {
    clearTimeout(waiting.timer)
    const { back } = waiting
    waiting = undefined
    back()
  }

  const limit = ms => ({ signal: AbortSignal.any([life.signal, AbortSignal.timeout(ms)]) })
  async function call(name, args) {
    const result = await mcp.server('homelab').callTool({ name, arguments: args }, limit(3e4))
    if (result.isError) throw Error(result.content?.[0]?.text ?? '')
    return result.structuredContent ?? JSON.parse(result.content[0].text)
  }
  async function read(uri) {
    const { contents } = await mcp.server('homelab').readResource({ uri }, limit(2e4))
    return JSON.parse(contents.find(c => typeof c.text === 'string').text)
  }

  const SOURCES = {
    alerts: [3e4, async () => {
      const { result } = await read('homelab://status/alerts')
      if (!Array.isArray(result?.data?.items)) throw Error('No alerts')
      alerts = result.data.items.filter(a => a.labels && (a.silenced || a.state === 'active' || !a.state))
      if (!alerts.some(a => a.silenced)) ends = new Map()
      else ends = new Map((await read('homelab://grafana/silences')).items.map(v => [v.silence_id ?? v.id, Date.parse(v.ends_at)]))
    }],
    memory: [6e4, () => history('memory')],
    cpu: [6e4, () => history('cpu')],
    pods: [3e4, async () => {
      clusters ??= (await read('homelab://kubernetes/clusters')).items.map(c => c.name)
      const lists = await Promise.all(clusters.map(async cluster => (await read(`homelab://kubernetes/clusters/${encodeURIComponent(cluster)}/workloads/pod?filter=${encodeURIComponent(PODS)}`)).result.map(p => ({ ...p, cluster }))))
      const here = new Set()
      for (const row of lists.flat()) {
        // Pods that ended, such as old builds, are not running anywhere.
        if (['Succeeded', 'Failed'].includes(row.status)) continue
        here.add(row.uid)
        // Views hold on to a pod while it lives.
        if (!pods.has(row.uid)) pods.set(row.uid, {})
        Object.assign(pods.get(row.uid), row, { restarts: Math.max(0, ...row.c.map(c => c[4] ?? 0)) })
      }
      for (const uid of pods.keys()) if (!here.has(uid)) pods.delete(uid)
    }],
    ...Object.fromEntries(['swap', 'disks', 'busy', 'health', 'ceph', 'osds'].map(name => [name, [6e4, async () => {
      readings[name] = (await call('grafana.promql.query', { query: QUERIES[name] })).result.map(({ metric, value }) => [metric, +value.value])
    }]])),
  }
  async function history(kind) {
    const end = Math.floor(Date.now() / 6e4) * 6e4, start = end - (POINTS - 1) * STEP
    const { result } = await call('grafana.promql.query', { query: QUERIES[kind], start: new Date(start).toISOString(), end: new Date(end).toISOString(), step: '15m' })
    for (const { metric, values } of result) {
      const n = machine(metric.cluster ?? '', metric.instance), line = Array(POINTS).fill(null)
      for (const { timestamp, value } of values) line[Math.round((Date.parse(timestamp) - start) / STEP)] = +value
      n.old = false
      n[kind] = line
      n.now[kind] = line.at(-1) ?? null
    }
  }
  function machine(cluster, name) {
    const key = `${cluster}/${name}`
    if (!nodes.has(key)) nodes.set(key, { id: key, cluster, name, memory: Array(POINTS).fill(null), cpu: Array(POINTS).fill(null), now: { memory: null, cpu: null }, pods: [] })
    return nodes.get(key)
  }

  function derive() {
    const now = Date.now()
    for (const n of nodes.values()) n.pods = []
    const named = new Set(alerts.filter(a => /CrashLoop/.test(a.labels.alertname)).map(a => `${a.labels.cluster}/${a.labels.namespace}/${a.labels.pod}`))
    for (const p of pods.values()) {
      const by = owner(p)
      p.by = by.name
      p.work = { cluster: p.cluster, kind: by.kind, namespace: p.ns, name: by.name }
      p.bad = s.restarting(p.work) ? '' : trouble(p) || (named.has(`${p.cluster}/${p.ns}/${p.name}`) ? 'Crash loop' : '')
      p.machine = p.node ? machine(p.cluster, p.node) : null
      p.machine?.pods.push(p)
    }
    s.nodes = [...nodes.values()].sort((a, b) => !a.cluster - !b.cluster || a.cluster.localeCompare(b.cluster) || a.name.localeCompare(b.name))
    s.bad = [...pods.values()].filter(p => p.bad).sort((a, b) => b.restarts - a.restarts)
    s.causes = causes({ alerts, nodes: s.nodes, pods: [...pods.values()], readings }).map(c => {
      const local = naps.get(c.key), quiet = c.alerts.every(a => a.silenced) ? Math.min(...c.alerts.map(a => Math.max(...a.silenced_by.map(v => ends.get(v) ?? now + 36e5)))) : 0
      const until = Math.max(quiet, local && local.trust > now ? local.until : 0)
      return { ...c, until: until > now ? until : 0, fixed: s.restarting(c.restart) }
    })
    s.emit()
  }

  /* Each reading has its own pace and may fail alone, keeping its last value. */
  async function round() {
    if (life.signal.aborted || document.hidden) return
    try {
      await mcp.ready()
      if (!mcp.servers().includes('homelab')) return s.status('Connect Homelab in Artifacts')
    } catch { return s.status('Can’t reach Homelab') }
    const now = Date.now(), jobs = Object.keys(SOURCES).filter(name => !(due[name] > now))
    for (const name of jobs) due[name] = Infinity
    // Homelab turns away more than a few readings at once.
    await Promise.all([0, 1, 2].map(async () => {
      while (jobs.length && !life.signal.aborted) {
        const name = jobs.shift(), [pace, load] = SOURCES[name]
        try { await load(); failed.delete(name) } catch { failed.add(name) }
        due[name] = Date.now() + (failed.has(name) ? 1e4 : pace)
        if (life.signal.aborted) return
        const all = ['alerts', 'pods', 'memory', 'cpu'].every(v => due[v] < Infinity && !failed.has(v))
        s.ready ||= all
        if (all && s.old) arrive()
        derive()
      }
    }))
    if (s.ready && !s.old) save()
    s.status(!failed.size ? s.ready && !s.old ? '' : 'Connecting' : failed.size === Object.keys(SOURCES).length ? 'Can’t reach Homelab' : `No news on ${[...new Set([...failed].map(v => ({ busy: 'disks', health: 'Ceph', ceph: 'Ceph', osds: 'Ceph', cpu: 'CPU' })[v] ?? v))].join(', ')}`)
    if (!live) void follow()
  }
  /* The next open starts with the last readings. */
  function save() {
    const few = line => line.map(v => v === null ? v : Math.round(v * 10) / 10)
    keep({
      at: Date.now(), alerts, clusters, readings, ends: [...ends],
      pods: [...pods.values()].map(({ by, work, bad, machine, ...row }) => row),
      nodes: [...nodes.values()].map(({ cluster, name, memory, cpu, now }) => ({ cluster, name, memory: few(memory), cpu: few(cpu), now })),
    })
  }
  async function restore() {
    const last = await kept()
    if (s.ready || !last?.nodes || !(Date.now() - last.at < 864e5)) return
    // What has already arrived is newer.
    const here = name => due[name] < Infinity && !failed.has(name)
    if (!here('alerts')) { alerts = last.alerts; ends = new Map(last.ends) }
    if (!here('pods')) for (const p of last.pods) pods.set(p.uid, p)
    for (const { cluster, name, ...rest } of last.nodes) if (!nodes.has(`${cluster}/${name}`)) Object.assign(machine(cluster, name), rest, { old: true })
    for (const name in last.readings) readings[name] ??= last.readings[name]
    clusters ??= last.clusters
    s.old = last.at
    s.ready = true
    derive()
  }
  function arrive() {
    s.old = 0
    for (const [key, n] of nodes) if (n.old) nodes.delete(key)
    // The list of clusters may have changed since.
    clusters = undefined
  }
  function soon(ms, name) {
    due[name] = Math.min(due[name] ?? 0, Date.now() + ms)
    setTimeout(round, ms + 50)
  }

  /* Homelab says when something changed. The regular round covers any gap. */
  async function follow() {
    const mine = live = new AbortController()
    let watchdog
    const alive = () => { clearTimeout(watchdog); watchdog = setTimeout(() => mine.abort(), 5e4) }
    try {
      alive()
      for await (const { method } of mcp.server('homelab').streamEvents({ name: 'status.changed', arguments: {} }, { signal: AbortSignal.any([mine.signal, life.signal]) })) {
        alive()
        if (method === 'notifications/events/terminated') break
        if (method !== 'notifications/events/event' || timer) continue
        timer = setTimeout(() => { timer = undefined; soon(0, 'alerts'); soon(0, 'pods') }, 2000)
      }
    } catch { /* The next round opens a new stream. */ }
    clearTimeout(watchdog)
    mine.abort()
    setTimeout(() => { if (live === mine) live = undefined }, 1e4)
  }

  function start() {
    s.status('Connecting')
    const wake = () => {
      if (!document.hidden) return void round()
      flush()
      live?.abort()
    }
    document.addEventListener('visibilitychange', wake)
    addEventListener('pagehide', flush)
    const poll = setInterval(round, 5000)
    life.signal.addEventListener('abort', () => { clearInterval(poll); clearTimeout(timer); document.removeEventListener('visibilitychange', wake); removeEventListener('pagehide', flush) })
    restore().catch(() => {})
    void round()
  }
  return s
}
const plain = error => cap(String(error?.message ?? '').replace(/^Error: /, '')).slice(0, 120)
