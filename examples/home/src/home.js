import { disconnect, recall, remember, standalone } from 'shell:bridge'
import { config } from 'shell:config'
import { BAD, DIM, SYS, YOU, clamp, dot, dots, drag, el, esc, mark, sheet, stage } from 'shell:dots'
import { ago, grouped, history, nameOf, read, stateText } from './smarthome.js'
import { createStore } from './store.js'
import { changeTask, taskList, taskLists } from './tasks.js'
import views from './views.js'

export function mount(root) {
  const h = createStore(config)
  h.more = section => everything(root, h, section)
  const { bar } = stage(root, h, views, { recall, remember })
  bar.action('Tasks, sensors and settings', 'M4 7h16M4 12h16M4 17h10', () => h.more())
  h.start()
  return () => { h.close(); root.replaceChildren() }
}

/* Tasks, messages and every device with its last day. */
function everything(root, h, section) {
  const { node, body, foot, closed } = sheet(root, h, section ?? 'Everything')
  const life = new AbortController(), signal = AbortSignal.any([life.signal, h.signal])
  closed(() => life.abort())
  const lists = section ? null : el('<div></div>', body), notes = section ? null : el('<div></div>', body), things = el('<div></div>', body)
  if (lists) {
    void tasks(lists, h, signal)
    read(h.server(), 'smarthome://notifications', signal).then(({ notifications = [] }) => {
      if (!notifications.length) return
      el('<h3>Messages</h3>', notes)
      for (const m of notifications.slice(-12).reverse()) el(`<div class="note"><b>${esc(m.title ?? 'Home Assistant')}</b>${esc(m.message ?? '')} <small>${ago(Date.parse(m.observed_at))}</small></div>`, notes)
    }).catch(() => {})
  }
  const shown = new Map()
  const draw = () => {
    if (!h.ready) return
    for (const group of grouped(h.rows())) {
      if (section && group.name !== section) continue
      let ul = shown.get(group.name)
      if (!ul) {
        if (!section) el(`<h3>${group.name}</h3>`, things)
        shown.set(group.name, ul = el('<ul></ul>', things))
      }
      for (const row of group.rows) {
        if (!shown.has(row.entity_id)) shown.set(row.entity_id, thing(ul, h, row.entity_id, signal))
        shown.get(row.entity_id)()
      }
    }
  }
  closed(h.on(draw))
  draw()
  if (!section && standalone()) el('<button>Sign out on this device</button>', foot).onclick = async () => {
    try { await disconnect(); location.replace('/') } catch (error) { h.toast(error.message) }
  }
  return node
}

function thing(ul, h, id, signal) {
  const li = el(`<li class="thing"><button aria-expanded="false"><span class="name">${esc(nameOf(h.row(id)))}</span><output></output></button></li>`, ul)
  const [line] = li.children, out = line.lastElementChild
  let more
  line.onclick = () => {
    li.classList.toggle('on', !more)
    line.setAttribute('aria-expanded', !more)
    if (more) { more.remove(); more = undefined; return }
    more = el('<div class="more"><div class="keys"></div></div>', li)
    keys(more, h, id)
    past(more, h.row(id), h, signal)
  }
  return () => {
    const row = h.row(id)
    if (row) out.textContent = stateText(row)
    more?.keys?.()
  }
}

const KEYS = [['play', 'Play'], ['pause', 'Pause'], ['stop', 'Stop'], ['turn_on', 'Turn on'], ['turn_off', 'Turn off']]
function keys(more, h, id) {
  const bar = more.firstElementChild, domain = id.split('.')[0]
  // Lamps, locks and scenes have better controls in the views.
  if (!['media_player', 'climate', 'switch'].includes(domain)) return
  more.keys = () => {
    const { state, actions = {} } = h.row(id) ?? {}
    const want = KEYS.filter(([verb]) => `${domain}.${verb}` in actions && ({ play: state !== 'playing', pause: state === 'playing', stop: ['playing', 'paused'].includes(state), turn_on: state === 'off', turn_off: state !== 'off' })[verb])
    if (bar.dataset.for === want.join()) return
    bar.dataset.for = want.join()
    bar.replaceChildren(...want.map(([verb, label]) => {
      const b = el(`<button>${label}</button>`)
      b.onclick = () => h.act(id, `${domain}.${verb}`)
      return b
    }))
  }
  more.keys()
  if (!h.row(id).actions?.['media_player.volume_set']) return
  const track = el(`<div class="loud" role="slider" tabindex="0" aria-label="${esc(nameOf(h.row(id)))} volume" aria-valuemin="0" aria-valuemax="100"></div>`, more)
  let held, from
  const now = () => held ?? h.row(id)?.values?.volume_level ?? 0
  const save = v => { h.act(id, 'media_player.volume_set', { volume_level: Math.round(v * 100) / 100 }) }
  const show = () => track.setAttribute('aria-valuenow', Math.round(now() * 100))
  dots(track, (g, w, H) => {
    const n = Math.floor(w / 6)
    for (let c = 0; c < n; c++) for (let r = 0; r < 3; r++) { const on = c / n < now(); dot(g, c * 6 + 3, H / 2 + (r - 1) * 6, on ? 2.1 : 1, on ? held === undefined ? SYS : YOU : DIM, on ? 1 : .45) }
  })
  drag(track, {
    start: i => { if (Math.abs(i.dy) > Math.abs(i.dx)) return false; from = now(); held = from },
    move: i => { held = clamp(from + i.dx / track.clientWidth); show() },
    end: (_, cancelled) => { if (!cancelled) save(held); setTimeout(() => { held = undefined }, 3000) },
    tap: i => { const b = track.getBoundingClientRect(); save(clamp((i.x - b.left) / b.width)) },
  })
  track.onkeydown = e => { const d = { ArrowRight: .05, ArrowLeft: -.05 }[e.key]; if (d) save(clamp(now() + d)) }
  show()
}

/* The last day in dots: a line for numbers, a band for states. */
async function past(more, row, h, signal) {
  if (row.history === false) return
  const note = el('<p role="status"><span>Reading the last day</span></p>', more)
  let data
  try { data = await history(h.server(), row.entity_id, 24, signal) }
  catch { if (!signal.aborted) note.firstElementChild.textContent = 'No history for this one'; return }
  const { points, start, end } = data
  if (!points.length) return void (note.firstElementChild.textContent = 'No changes in the last day')
  const values = points.map(p => p.state?.trim() ? +p.state : NaN), known = values.filter(Number.isFinite)
  const numeric = known.length > 0, low = Math.min(...known), high = Math.max(...known)
  const canvas = dots(more, (g, w, H) => {
    const cols = Math.floor(w / 6), rows = Math.floor(H / 6)
    let k = -1
    for (let c = 0; c < cols; c++) {
      const at = start + (c + 1) / cols * (end - start)
      let hot = false
      while (k + 1 < points.length && points[k + 1].at <= at) { k++; hot ||= lively(points[k].state) }
      if (k < 0) { dot(g, c * 6 + 3, H - 3, 1, DIM, .3); continue }
      const bad = ['unavailable', 'unknown'].includes(points[k].state), top = numeric && Number.isFinite(values[k]) ? Math.round((high > low ? (values[k] - low) / (high - low) : .5) * (rows - 1)) : -1
      for (let r = 0; r < rows; r++) {
        const y = H - r * 6 - 3
        if (numeric) dot(g, c * 6 + 3, y, r === top ? 2.5 : r < top ? 1.6 : 1, r === top ? YOU : r < top ? SYS : DIM, r === top ? 1 : r < top ? .5 : .3)
        else if (r < 5) { const on = hot || lively(points[k].state); dot(g, c * 6 + 3, y - 12, bad ? 1.4 : on ? 2.4 : 1, bad ? BAD : on ? YOU : DIM, on || bad ? 1 : .4) }
      }
    }
  })
  note.before(canvas)
  const changes = Math.max(0, points.length - 1)
  note.innerHTML = `<span>24 hours ago</span><span>${numeric ? high > low ? `${esc(stateText(row, String(low)))} to ${esc(stateText(row, String(high)))}` : 'Steady' : `${changes} ${changes === 1 ? 'change' : 'changes'}`}</span><span>Now</span>`
}
const lively = state => !['off', 'closed', 'locked', 'idle', 'standby', 'unavailable', 'unknown', 'not_home', undefined].includes(state)

/* Home Assistant's own task lists. */
async function tasks(parent, h, signal) {
  const server = h.server()
  let lists
  try { lists = await taskLists(server, signal) } catch { return }
  for (const target of lists.filter(list => list.available)) {
    const box = el('<section></section>', parent)
    let busy = false
    const change = async (list, what) => {
      if (busy) return
      busy = true
      const { status, list: next } = await changeTask(server, list, ['todo_add_item', 'todo_complete_item'], what, signal, () => {})
      busy = false
      if (signal.aborted) return
      if (!['observed', 'pending'].includes(status)) h.toast(status === 'changed' ? 'The list changed. Try again.' : 'That may not have saved')
      if (next) draw(next)
    }
    const draw = list => {
      const open = list.items.filter(item => item.status === 'needs_action')
      box.innerHTML = `<h3>${esc(target.name)}</h3>`
      const ul = el('<ul></ul>', box)
      for (const item of open) {
        const li = el(`<li>${mark(esc(item.summary))}<span class="name">${esc(item.summary)}</span></li>`, ul)
        li.firstElementChild.disabled = !list.canComplete
        li.firstElementChild.onclick = () => { li.style.opacity = .4; void change(list, { uid: item.uid }) }
      }
      if (!open.length) el('<li class="none">Nothing to do</li>', ul)
      if (!list.canAdd) return
      const form = el(`<form class="add"><input aria-label="Add to ${esc(target.name)}" placeholder="Add to ${esc(target.name)}" maxlength="250" enterkeyhint="done"></form>`, box), input = form.firstElementChild
      form.onsubmit = e => {
        e.preventDefault()
        const summary = input.value.trim()
        if (summary) void change(list, { summary })
      }
    }
    try { draw(await taskList(server, target, signal)) } catch { box.remove() }
  }
}
