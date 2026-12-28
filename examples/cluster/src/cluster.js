import { notifications, recall, remember, standalone } from 'shell:bridge'
import { navigation } from 'shell:navigation'
import { el, esc, sheet, stage } from 'shell:dots'
import { createStore } from './store.js'
import { cap, times } from './words.js'
import views from './views.js'

export function mount(root) {
  const s = createStore()
  s.more = pod => logs(root, s, pod)
  const { bar, show } = stage(root, s, views, { recall, remember })
  bar.action('Find a pod, and alerts', 'M10.5 4a6.5 6.5 0 1 1 0 13 6.5 6.5 0 0 1 0-13M15.5 15.5L20 20', () => find(root, s, pod => {
    s.focus = pod.pods ? { node: pod.id } : { node: pod.machine.id, pod: pod.uid }
    show(0)
  }))
  let episode
  const open = route => {
    const [view, cluster, a, b, name, uid] = route.split(/[?#]/)[0].split('/').slice(1).map(part => { try { return decodeURIComponent(part) } catch { return '' } })
    if (view === 'alerts') { episode = cluster; show(2) }
    if (view === 'nodes' && a) { s.focus = { node: `${cluster}/${a}` }; show(0) }
    if (view === 'workloads' && a === 'pod' && name) { wanted = { cluster, ns: b, name, uid }; show(0) }
  }
  let wanted
  // A link names an alert or a pod that is only known after the first reading.
  s.on(() => {
    if (!s.ready) return
    if (episode) { const cause = s.causes.find(c => c.alerts.some(a => a.episode === episode)); episode = undefined; if (cause) { s.focus = { cause: cause.key }; s.emit() } }
    if (wanted) { const pod = s.pods().find(p => p.cluster === wanted.cluster && p.ns === wanted.ns && p.name === wanted.name); wanted = undefined; if (pod?.machine) { s.focus = { node: pod.machine.id, pod: pod.uid }; s.emit() } }
  })
  open(navigation.current())
  const leave = navigation.subscribe(open)
  s.start()
  return () => { leave(); s.close(); root.replaceChildren() }
}

function find(root, s, go) {
  const { body, foot, close, closed } = sheet(root, s, 'Find')
  const input = el('<input class="find" type="search" aria-label="Find a pod or machine" placeholder="A pod, namespace or machine" enterkeyhint="search" autocomplete="off" autocapitalize="none" spellcheck="false">', body), ul = el('<ul></ul>', body)
  const draw = () => {
    const words = input.value.toLowerCase().split(/\s+/).filter(Boolean), hit = text => words.every(w => text.toLowerCase().includes(w))
    const machines = s.nodes.filter(n => n.pods.length && hit(`${n.name} ${n.cluster}`))
    const pods = words.length ? s.pods().filter(p => p.machine && hit(`${p.name} ${p.ns} ${p.node} ${p.cluster}`)).sort((a, b) => !!b.bad - !!a.bad || a.by.localeCompare(b.by)) : s.bad.filter(p => p.machine)
    const rows = [...machines, ...pods].slice(0, 60)
    ul.replaceChildren(...rows.map(v => {
      const li = el(v.pods ? `<li><button class="hit"><b>${esc(v.name)}</b><small>${esc(cap(v.cluster))}, ${times(v.pods.length, 'pod')}</small></button></li>`
        : `<li><button class="hit"><b>${esc(v.by)}</b><small class="${v.bad ? 'bad' : ''}">${v.bad ? `${esc(v.bad)}, ` : ''}${esc(v.ns)} on ${esc(v.node)}</small></button></li>`)
      li.firstElementChild.onclick = () => { close(); go(v) }
      return li
    }))
    if (!rows.length) el(`<li class="none">${s.ready ? 'Nothing by that name' : 'Loading'}</li>`, ul)
  }
  input.oninput = draw
  input.focus()
  draw()
  let drawn = s.ready
  closed(s.on(() => { if (!drawn && s.ready) { drawn = true; draw() } }))
  if (standalone()) {
    alerts(foot, 'cluster-explorer-critical', 'critical', 'Tell me about critical alerts', text => s.toast(text))
    alerts(foot, 'cluster-warning', 'warning', 'Tell me about warnings', text => s.toast(text))
  }
}

async function alerts(foot, id, severity, label, say) {
  const button = el(`<button aria-pressed="false">${label}</button>`, foot)
  let on = false
  const set = v => { on = v; button.setAttribute('aria-pressed', v) }
  button.onclick = async () => {
    set(!on)
    try {
      if (!on) return await notifications.unsubscribe(id)
      await notifications.subscribe({
        id, server: 'homelab',
        event: { name: 'alert.transition', arguments: { severity } },
        notification: { title: severity === 'critical' ? 'Critical alert' : 'New warning', body: 'Open Cluster to see what is wrong.', url: '/alerts/{{data.episode}}', tag: 'cluster-{{id}}' },
      })
    } catch (error) {
      set(!on)
      say(error.message)
    }
  }
  try { set((await notifications.listSubscriptions()).some(rule => rule.id === id)) } catch { /* Leave it off. */ }
}

function logs(root, s, pod) {
  const { body, closed } = sheet(root, s, 'Logs')
  const names = pod.c.filter(c => !(c[1] === 'terminated' && c[2] === 'Completed')).map(c => c[0])
  let container = names[0] ?? pod.c[0]?.[0], instance = 'current', open = true
  closed(() => { open = false })
  el(`<p class="log-name">${esc(pod.name)}</p>`, body)
  const choices = el('<div class="picks"></div>', body), out = el('<pre class="log" tabindex="0"></pre>', body)
  const pick = (label, on, act) => { const b = el(`<button aria-pressed="${on}">${esc(label)}</button>`, choices); b.onclick = act }
  async function load() {
    choices.replaceChildren()
    if (pod.restarts) for (const [v, label] of [['current', 'Now'], ['previous', 'Before the restart']]) pick(label, v === instance, () => { instance = v; load() })
    if (names.length > 1) for (const name of names) pick(name, name === container, () => { container = name; load() })
    const mine = `${container} ${instance}`
    out.textContent = 'Reading'
    let text
    try { text = (await s.logs(pod, container, instance)).trimEnd() || 'Nothing written yet' } catch { text = 'No logs to read here' }
    if (!open || mine !== `${container} ${instance}`) return
    out.textContent = text
    body.scrollTop = body.scrollHeight
  }
  void load()
}
