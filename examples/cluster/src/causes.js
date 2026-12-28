import { age, all, cap, count, phrase, times } from './words.js'

export const HOT = 85
const MEMORY = /Memory|Swap|MajorPages|OOM/, DISK = /Filesystem|DiskSpace|DiskFull/, BUSY = /DiskIO|DiskSaturation/
const KINDS = { deployment: 'deployment', statefulset: 'stateful_set', daemonset: 'daemon_set' }
const RESTARTS = ['deployment', 'stateful_set', 'daemon_set']

/* The thing that made a pod. A replica set belongs to a deployment with the same name before its hash. */
export function owner({ name, owner: [kind, by] = [] }) {
  if (kind === 'replica_set') return { kind: 'deployment', name: by.replace(/-[a-z\d]{5,10}$/, '') }
  return by ? { kind, name: by } : { name: name.replace(/-[a-f\d]{8,10}-\w{5}$/, '') }
}
export const restartable = kind => RESTARTS.includes(kind)

export function trouble(pod, now = Date.now()) {
  const { status, created, c = [] } = pod
  for (const [, state, reason, ready, restarts] of c) {
    if (/CrashLoop/.test(reason)) return 'Crash loop'
    if (/BackOff|Err|Invalid/.test(reason) || state === 'terminated' && !ready && reason !== 'Completed') return phrase(reason ?? 'Stopped')
    if (state === 'running' && !ready && restarts > 5) return 'Crash loop'
  }
  return status === 'Pending' && now - Date.parse(created) > 3e5 ? 'Waiting to start' : ''
}

/* Many alerts share one cause. Group them by what a person would go and fix. */
export function causes({ alerts, nodes = [], pods = [], readings = {} }) {
  const groups = new Map()
  const put = (key, base, alert) => {
    if (!groups.has(key)) groups.set(key, { key, alerts: [], ...base })
    groups.get(key).alerts.push(alert)
  }
  const busy = []
  for (const a of alerts) {
    if (a.inhibited) continue
    const l = a.labels ?? {}, name = l.alertname ?? 'Alert', cluster = l.cluster ?? ''
    const machine = /^(Node|Host)/.test(name) && (l.node ?? l.instance?.replace(/:\d+$/, ''))
    if (/ceph/i.test(name)) put('ceph', { type: 'ceph' }, a)
    else if (machine && DISK.test(name)) put(`disk/${cluster}/${machine}`, { type: 'disk', cluster, machine }, a)
    else if (machine && MEMORY.test(name)) put(`memory/${cluster || machine}`, { type: 'memory', cluster, machine }, a)
    else if (machine && BUSY.test(name)) busy.push([a, cluster, machine])
    else if (name.startsWith('Kube') && l.namespace && (l.deployment ?? l.statefulset ?? l.daemonset ?? l.pod)) {
      const pod = l.pod && (pods.find(p => p.cluster === cluster && p.ns === l.namespace && p.name === l.pod) ?? { name: l.pod })
      const kind = Object.keys(KINDS).find(k => l[k]), by = kind ? { kind: KINDS[kind], name: l[kind] } : owner(pod)
      put(`work/${cluster}/${l.namespace}/${by.name}`, { type: 'work', cluster, ns: l.namespace, name: by.name }, a)
    } else put(`other/${cluster}/${name}`, { type: 'other', cluster, alert: name }, a)
  }
  for (const [a, cluster, machine] of busy) {
    const near = groups.get(`memory/${cluster || machine}`)
    // A machine that swaps also wears out its disk.
    if (near?.alerts.some(b => on(b) === machine)) near.alerts.push(a)
    else put(`busy/${cluster}/${machine}`, { type: 'busy', cluster, machine }, a)
  }
  const context = { nodes, pods, readings }
  return [...groups.values()].map(g => ({
    ...g, count: g.alerts.length, since: Math.min(...g.alerts.map(a => Date.parse(a.starts_at) || Date.now())),
    critical: g.alerts.some(a => a.labels?.severity === 'critical'), ...DESCRIBE[g.type](g, context),
  })).sort((a, b) => b.critical - a.critical || b.count - a.count || a.key.localeCompare(b.key))
}

const on = a => a.labels.node ?? a.labels.instance?.replace(/:\d+$/, '')
const named = (g, pattern) => [...new Set(g.alerts.filter(a => pattern.test(a.labels.alertname)).map(on))].sort()
const at = (list, cluster, machine) => (list ?? []).filter(([l]) => (l.cluster ?? '') === cluster && l.instance === machine)
const percent = v => `${Math.round(v)}%`

const DESCRIBE = {
  disk({ cluster, machine, alerts }, { readings }) {
    const list = at(readings.disks, cluster, machine).map(([l, v]) => [l.mountpoint.split('/').at(-1) || 'system', v, l.fstype])
    const real = list.filter(([, , type]) => !/^(fuse|nfs|cifs)/.test(type)), disks = (real.length ? real : list).sort((a, b) => b[1] - a[1])
    if (!disks.length) return { title: `${machine} is running out of space`, text: `${count(alerts.length, 'disk alert')}, but no reading of how full the disks are.`, pic: since(alerts) }
    const [[top, full]] = disks, more = disks.slice(1).filter(([, v]) => v >= 90).length
    return {
      title: full >= 99.5 ? `${machine} is full` : `${machine} is nearly full`,
      text: `${top} ${full >= 99.5 ? 'has no space left' : `is ${percent(full)} full`}. ${more ? `${count(more, 'more disk')} ${more === 1 ? 'is' : 'are'} above 90%.` : ''}`.trim(),
      pic: { type: 'bars', bars: short(disks.slice(0, 9)) },
    }
  },
  memory(g, { nodes, readings }) {
    const hit = named(g, MEMORY), low = named(g, /Memory(High|Low|Util|Press)|OOM/), swapping = named(g, /Swap|MajorPages/), worn = named(g, BUSY)
    const disk = worn.length ? ` ${worn.length === 1 ? `The disk on ${worn[0]} is` : `The disks on ${all(worn)} are`} struggling too.` : ''
    const find = name => nodes.find(n => n.cluster === g.cluster && n.name === name)
    if (hit.length > 1) {
      const known = nodes.filter(n => n.cluster === g.cluster && n.now.memory !== null).sort((a, b) => b.now.memory - a.now.memory)
      const used = hit.map(name => find(name)?.now.memory).filter(Number.isFinite), room = known.at(-1)
      return {
        title: `${cap(g.cluster)} is short of memory`,
        text: `${all(hit)} are ${used.length ? `above ${Math.floor((Math.min(...used) - .01) / 5) * 5}%` : 'short'}${swapping.length ? ' and using swap' : ''}.${room?.now.memory < 60 ? ` ${room.name} has room at ${percent(room.now.memory)}.` : ''}${disk}`,
        pic: known.length ? { type: 'bars', bars: known.slice(0, 9).map(n => [n.name, n.now.memory]) } : since(g.alerts),
      }
    }
    const [name] = hit, memory = find(name)?.now.memory, swap = at(readings.swap, g.cluster, name)[0]?.[1]
    const bars = [['Memory', memory], ['Swap', swap]].filter(([, v]) => Number.isFinite(v))
    return {
      title: low.length ? `${name} is low on memory` : `${name} is swapping`,
      text: (bars.length ? `${cap(all(bars.map(([what, v]) => `${what.toLowerCase()} is at ${percent(v)}`)))}.` : 'No reading of how much it uses.') + disk,
      pic: bars.length ? { type: 'bars', bars } : since(g.alerts),
    }
  },
  busy({ cluster, machine, alerts }, { readings }) {
    const list = at(readings.busy, cluster, machine).map(([l, v]) => [l.device, v]).sort((a, b) => b[1] - a[1])
    return {
      title: `The disk on ${machine} is struggling`,
      text: list.length ? `${list[0][0]} is busy ${percent(list[0][1])} of the time.` : 'No reading of how busy it is.',
      pic: list.length ? { type: 'bars', bars: list.slice(0, 6) } : since(alerts),
    }
  },
  work({ cluster, ns, name, alerts }, { pods }) {
    const mine = pods.filter(p => p.cluster === cluster && p.ns === ns && owner(p).name === name)
    const crashing = alerts.some(a => /Crash/.test(a.labels.alertname)) || mine.some(p => p.bad === 'Crash loop')
    const kind = owner(mine[0] ?? {name}).kind ?? alerts.map(a => Object.keys(KINDS).find(k => a.labels[k])).filter(Boolean).map(k => KINDS[k])[0]
    const worst = mine.reduce((a, b) => b.restarts > (a?.restarts ?? -1) ? b : a, null)
    return {
      title: crashing ? `${name} keeps crashing` : `${name} is not all running`,
      text: crashing && worst ? `It has restarted ${times(worst.restarts, 'time')}${worst.node ? ` on ${worst.node}` : ''}.`
        : mine.length ? `${mine.filter(p => !p.bad).length} of ${times(mine.length, 'pod')} running in ${ns}.` : `None of its pods exist in ${ns}.`,
      pic: crashing && worst ? { type: 'crash', count: worst.restarts } : since(alerts),
      restart: restartable(kind) ? { cluster, kind, namespace: ns, name } : undefined,
    }
  },
  ceph({ critical, alerts }, { readings }) {
    const sets = new Map()
    const set = l => {
      const key = l.k8s_cluster_name || l.cluster
      if (!sets.has(key)) sets.set(key, { name: cap(key), osds: [], used: null, notes: new Set(), bad: false })
      return sets.get(key)
    }
    for (const [l, v] of readings.osds ?? []) set(l).osds.push(v === 1)
    for (const [l, v] of readings.ceph ?? []) set(l).used = v
    for (const [l] of readings.health ?? []) { const s = set(l); s.notes.add(CEPH[l.name] ?? phrase(l.name.toLowerCase()).toLowerCase()); s.bad ||= l.severity === 'HEALTH_ERR' }
    const list = [...sets.values()].sort((a, b) => a.name.localeCompare(b.name)), said = list.filter(s => s.notes.size)
    return {
      title: critical || list.some(s => s.bad) ? 'Ceph is in trouble' : 'Ceph has warnings',
      text: said.map(({ name, notes }) => { const n = [...notes]; return `${name}: ${all(n.length > 3 ? [...n.slice(0, 2), `${n.length - 2} more`] : n)}.` }).join(' ') || 'No reading of what it warns about.',
      pic: list.some(s => s.osds.length) ? { type: 'ceph', sets: list } : since(alerts),
    }
  },
  other({ alert, cluster, alerts }) {
    const where = [...new Set(alerts.map(a => a.labels.node ?? a.labels.pod ?? a.labels.job_name ?? a.labels.persistentvolumeclaim ?? a.labels.service ?? a.labels.instance).filter(Boolean))]
    return {
      title: phrase(alert.replace(/^Kube(?=[A-Z])/, '')),
      text: `${where.length ? `On ${all(where.length > 3 ? [...where.slice(0, 2), `${where.length - 2} more`] : where)}` : 'No target named'}${cluster ? `, in ${cap(cluster)}` : ''}.`,
      pic: since(alerts),
    }
  },
}
const CEPH = {
  RECENT_MGR_MODULE_CRASH: 'a manager module crashed', RECENT_CRASH: 'a daemon crashed', BLUESTORE_SLOW_OP_ALERT: 'slow disks',
  MON_DISK_LOW: 'a monitor is low on space', AUTH_INSECURE_CLIENT_KEY_TYPE: 'old insecure keys', AUTH_INSECURE_KEYS_ALLOWED: 'old insecure keys',
  AUTH_INSECURE_KEYS_CREATABLE: 'old insecure keys', OSD_DOWN: 'a disk is down', OSD_NEARFULL: 'a disk is nearly full', OSD_FULL: 'a disk is full',
  PG_DEGRADED: 'missing copies of data', PG_AVAILABILITY: 'data out of reach', MON_CLOCK_SKEW: 'clocks disagree', MON_DOWN: 'a monitor is down', SLOW_OPS: 'slow requests',
}
const since = alerts => { const [n, unit] = age(Math.min(...alerts.map(a => Date.parse(a.starts_at) || Date.now()))); return { type: 'since', n, unit } }
function short(bars) {
  const numbered = bars.map(([name]) => name.match(/^([a-z]+)(\d+)$/i))
  return numbered.every(m => m && m[1] === numbered[0][1]) ? bars.map(([, v], i) => [numbered[i][2], v]) : bars.map(([name, v]) => [name, v])
}

/* What to silence so that these alerts, and the same ones after a restart, stay quiet. */
export function silences(cause) {
  const sets = new Map()
  for (const { labels: l } of cause.alerts) {
    const by = ['deployment', 'statefulset', 'daemonset', 'pod', 'node', 'instance'].find(k => l[k] && !(k === 'pod' && cause.type !== 'work'))
    const key = JSON.stringify([by, l.cluster ?? '', cause.type === 'work' ? l.namespace : ''])
    if (!sets.has(key)) sets.set(key, { by, cluster: l.cluster ?? '', ns: cause.type === 'work' ? l.namespace : '', names: new Set(), targets: new Set() })
    const set = sets.get(key)
    set.names.add(exact(l.alertname))
    if (by) set.targets.add(by === 'pod' ? `${exact(cause.name)}-.+` : exact(l[by]))
  }
  return [...sets.values()].map(({ by, cluster, ns, names, targets }) => [
    { name: 'alertname', operator: '=~', value: [...names].join('|') },
    { name: 'cluster', operator: '=', value: cluster },
    ...(ns ? [{ name: 'namespace', operator: '=', value: ns }] : []),
    // A Ceph manager changes its address when it moves.
    ...(by && cause.type !== 'ceph' ? [{ name: by, operator: '=~', value: [...targets].join('|') }] : []),
  ])
}
const exact = text => text.replace(/[\\^$.*+?()[\]{}|]/g, '\\$&')
