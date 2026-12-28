import { BAD, DIM, SYS, YOU, calm, clamp, digits, digitsWidth, dot, dots, drag, ease, el, esc, keyed, level } from 'shell:dots'
import { HOT, restartable } from './causes.js'
import { POINTS } from './store.js'
import { cap, nap, times } from './words.js'

const whole = v => v === null || v === undefined ? '' : `${Math.round(v)}%`

/* Worlds: a machine is a disc and each dot is one of its pods. */
function worlds(app, s) {
  let sel = null, pick = null, zoom = 0, prev = 0, at = [], ghost = null, layout = {}
  const top = el('<header class="wo-top"><h1></h1><button class="plain" hidden>All machines</button></header>', app), [heading, back] = top.children
  const sky = el('<div class="wo-sky"></div>', app), pane = el('<div class="wo-pane"></div>', app)
  const tags = new Map(), caps = new Map()
  const discs = () => s.nodes.filter(n => n.pods.length)
  const rad = n => Math.sqrt(n.pods.length), tag = 48

  /* Try every cluster in one row or two, and keep whatever makes the discs biggest. */
  function home(w, H) {
    const list = discs(), sign = `${w} ${H} ${list.map(n => `${n.id}${n.pods.length}`)}`
    if (layout.sign === sign) return layout.spots
    const sets = [...Map.groupBy(list, n => n.cluster)]
    let best
    for (let mask = 0; mask < 1 << sets.length; mask++) {
      const rows = sets.flatMap(([cluster, all], i) => {
        const cut = mask >> i & 1 ? Math.ceil(all.length / 2) : all.length
        return [{ cluster, list: all.slice(0, cut) }, { list: all.slice(cut) }].filter(r => r.list.length)
      })
      let k = 11
      for (const r of rows) k = Math.min(k, (w - 24 - r.list.length * 26) / r.list.reduce((a, n) => a + 2 * rad(n), 0))
      k = Math.min(k, (H - rows.length * (tag + 22) - sets.length * 26) / rows.reduce((a, r) => a + 2 * Math.max(...r.list.map(rad)), 0))
      if (!best || k > best.k * 1.04) best = { k, rows }
    }
    const spots = new Map(), heads = new Map()
    if (best) {
      const { rows } = best, k = Math.max(1, best.k)
      const used = rows.reduce((a, r) => a + 2 * k * Math.max(...r.list.map(rad)) + tag + 22, sets.length * 26), air = Math.max(0, (H - used) / rows.length)
      let y = 0
      for (const r of rows) {
        const big = Math.max(...r.list.map(rad)) * k
        if (r.cluster !== undefined) { heads.set(r.cluster, y); y += 26 }
        y += 11 + big + air / 2
        const free = (w - 24 - r.list.reduce((a, n) => a + 2 * k * rad(n), 0)) / r.list.length
        let x = 12
        for (const n of r.list) { const q = rad(n) * k; spots.set(n, { x: x + free / 2 + q, y, r: q }); x += 2 * q + free }
        y += big + 11 + tag + air / 2
      }
    }
    for (const [cluster, node] of caps) if (!heads.has(cluster)) { node.remove(); caps.delete(cluster) }
    for (const [cluster, y] of heads) {
      if (!caps.has(cluster)) caps.set(cluster, el(`<p class="wo-cap">${esc(cap(cluster))}</p>`, sky))
      caps.get(cluster).style.top = `${y}px`
    }
    layout = { sign, spots }
    return spots
  }

  dots(sky, (g, w, H, now) => {
    const dt = Math.min(50, now - prev); prev = now
    zoom = clamp(zoom + (sel ? 1 : -1) * dt / (calm ? 1 : 420))
    if (!sel && !zoom) ghost = null
    const e = zoom < .5 ? 4 * zoom ** 3 : 1 - (-2 * zoom + 2) ** 3 / 2, spots = home(w, H), focus = sel ?? ghost
    at = []
    let i = 0
    for (const [n, o] of spots) {
      const me = n === focus, R = Math.min(w, H) / 2 - 24, cpu = n.now.cpu ?? 0, t = tags.get(n.id)
      let { x, y, r } = o, a = 1
      if (focus && spots.has(focus)) {
        if (me) { x += (w / 2 - x) * e; y += (H / 2 - y) * e; r += (R - r) * e }
        else { const f = spots.get(focus), d = Math.atan2(o.y - f.y, o.x - f.x); x += Math.cos(d) * e * 260; y += Math.sin(d) * e * 260; a = 1 - e }
      }
      n.spin = (n.spin ?? i++) + (calm ? 0 : dt * (.00002 + cpu * .000009) * (me ? 1 - e * .93 : 1))
      if (t) { t.style.transform = `translate(${o.x}px, ${o.y + o.r + 11}px) translateX(-50%)`; t.style.opacity = 1 - e * 1.6; t.style.visibility = e > .6 ? 'hidden' : '' }
      if (a <= 0) continue
      const c = r / Math.sqrt(n.pods.length), size = Math.min(c * .38, 15), mem = (n.now.memory ?? 0) / 100, m = Math.round((r + 8) * .92)
      for (let k = 0; k < m; k++) { const q = k / m * 6.283 - 1.571, on = k / m < mem; dot(g, x + Math.cos(q) * (r + 8), y + Math.sin(q) * (r + 8), on ? 1.7 : 1, on ? mem * 100 >= HOT ? BAD : SYS : DIM, a * (on ? .9 : .35)) }
      n.pods.forEach((p, k) => {
        const q = k * 2.39996 + n.spin, d = c * Math.sqrt(k + .5) * .97, px = x + Math.cos(q) * d, py = y + Math.sin(q) * d
        if (me) at.push([p, px, py])
        const mine = me && pick === p, kin = me && pick && pick.ns === p.ns
        if (p.bad) {
          const beat = calm ? .5 : now / 1500 % 1
          g.globalAlpha = a * (1 - beat); g.strokeStyle = BAD; g.lineWidth = 1.5; g.beginPath(); g.arc(px, py, size + beat * (12 + e * 12), 0, 7); g.stroke()
          dot(g, px, py, size * 1.35, BAD, a)
        } else dot(g, px, py, size * (mine ? 1.3 : 1), mine || kin ? YOU : SYS, a * (me && pick ? mine ? 1 : kin ? .85 : .3 : .92))
        if (mine) { g.globalAlpha = a; g.strokeStyle = YOU; g.lineWidth = 2; g.beginPath(); g.arc(px, py, size * 1.35 + 5, 0, 7); g.stroke() }
      })
    }
  })
  const nearest = i => { const b = sky.getBoundingClientRect(); return at.map(([p, x, y]) => [p, Math.hypot(i.x - b.left - x, i.y - b.top - y)]).sort((a, b) => a[1] - b[1])[0] }
  const touch = i => { const v = nearest(i); if (v && v[1] < 44 && pick !== v[0]) { pick = v[0]; show() } }
  function open(n, p = null) { sel = ghost = n; pick = p; show() }
  function shut() { sel = pick = null; show() }
  drag(sky, {
    slop: 3, start: () => !!sel, move: touch,
    tap: i => {
      if (sel) { const v = nearest(i); return v && v[1] < 44 ? touch(i) : shut() }
      const b = sky.getBoundingClientRect(), hit = [...home(b.width, b.height)].find(([, o]) => Math.hypot(i.x - b.left - o.x, i.y - b.top - o.y) < o.r + 14)
      if (hit) open(hit[0])
    },
  })
  back.onclick = shut
  app.tabIndex = -1
  app.addEventListener('keydown', e => {
    if (e.key === 'Escape') shut()
    const d = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key]
    if (d && sel) { e.preventDefault(); const l = sel.pods; pick = l.at((l.indexOf(pick) + d) % l.length); show() }
  })

  let drawn
  function fill(html) {
    // Leave the buttons alone unless their words changed.
    if (drawn === html) return false
    pane.innerHTML = drawn = html
    return true
  }
  function show() {
    if (s.focus) { const { node, pod } = s.focus, n = s.nodes.find(v => v.id === node); if (n?.pods.length) { sel = ghost = n; pick = n.pods.find(p => p.uid === pod || p.name === pod) ?? null; s.focus = null } else if (s.ready) s.focus = null }
    if (sel && !sel.pods.length) sel = pick = null
    if (pick && !sel.pods.includes(pick)) pick = null
    const list = discs()
    for (const [id, node] of tags) if (!list.some(n => n.id === id)) { node.remove(); tags.delete(id) }
    for (const n of list) {
      if (!tags.has(n.id)) { const b = el(`<button class="wo-tag"><b>${esc(n.name)}</b><small></small></button>`, sky); b.onclick = () => open(n); tags.set(n.id, b) }
      tags.get(n.id).lastElementChild.textContent = n.now.memory >= HOT ? `RAM ${whole(n.now.memory)}` : times(n.pods.length, 'pod')
    }
    back.hidden = !sel
    heading.textContent = sel ? cap(sel.name) : !s.ready ? 'Cluster' : s.bad.length ? `${s.bad.length} failing` : 'All well'
    app.classList.toggle('in', !!sel)
    if (!sel) {
      if (fill(s.bad.map((p, i) => `<button class="wo-bad" data-i="${i}"><svg viewBox="0 0 12 12"><circle cx="6" cy="6" r="5"/></svg><span><b>${esc(p.by)}</b><small>${esc(p.bad)}${p.node ? ` on ${esc(p.node)}` : ''}</small></span><output>${times(p.restarts, 'restart')}</output></button>`).join('') || (s.ready ? '<p class="wo-hint">Each dot is a pod. Tap a machine to go in.</p>' : ''))) {
        const list = [...s.bad]
        pane.querySelectorAll('.wo-bad').forEach(b => { b.onclick = () => { const p = list[b.dataset.i]; if (p.machine) open(p.machine, p); else s.logs && s.more(p) } })
      }
    } else if (!pick) {
      fill(`<p class="wo-big">${times(sel.pods.length, 'pod')} in ${times(new Set(sel.pods.map(p => p.ns)).size, 'namespace')}</p><p>${sel.now.cpu === null ? 'No reading of its load.' : `CPU ${whole(sel.now.cpu)}. Memory ${whole(sel.now.memory)}.`}</p><p class="wo-hint">Drag over the dots to read them.</p>`)
    } else {
      const mine = pick, busy = s.restarting(mine.work)
      if (fill(`<p class="wo-big">${esc(mine.by)}</p><p>${esc(mine.ns)}, ${times(sel.pods.filter(p => p.ns === mine.ns).length, 'pod')} here</p><p class="${mine.bad ? 'bad' : ''}">${busy ? 'Restarting' : esc(mine.bad || mine.status)}. ${times(mine.restarts, 'restart')}.</p><div class="acts" data-id="${esc(mine.uid)}">${restartable(mine.work.kind) && !busy ? '<button class="go">Restart</button>' : ''}<button class="log">Logs</button></div>`)) {
        const go = pane.querySelector('.go')
        if (go) go.onclick = () => s.restart(mine.work)
        pane.querySelector('.log').onclick = () => s.more(mine)
      }
    }
  }
  s.on(show); show()
}

/* Rack: every machine on one wall, and one finger moves them all through the day. */
function rack(app, s) {
  let kind = 'memory', share = null, big = null, sign, rows = []
  const top = el('<header class="ra-top"><div class="seg" role="group" aria-label="Show"><button>Memory</button><button>CPU</button></div></header>', app)
  const when = () => new Date(Date.now() - (share === null ? 0 : (1 - share) * 864e5)), kinds = ['memory', 'cpu']
  top.prepend(dots(top, (g, w, h) => { const d = when(); digits(g, `${d.getHours() % 12 || 12}:${String(d.getMinutes()).padStart(2, '0')}`, 0, 0, Math.min(6, h / 7), share === null ? SYS : YOU, 0) }, 'top-clock'))
  const segs = [...top.querySelectorAll('.seg button')]
  segs.forEach((b, i) => { b.onclick = () => { kind = kinds[i]; show() } })
  const body = el('<div class="ra-body"></div>', app)
  el('<p class="ra-foot">The last 24 hours. Drag to look back, let go for now.</p>', app)
  const value = n => n[kind][share === null ? POINTS - 1 : Math.round(share * (POINTS - 1))]
  const scrub = x => { const b = [...body.querySelectorAll('.ra-chart')].map(c => c.getBoundingClientRect()).find((b, i, l) => x >= b.left && x <= b.right || i === l.length - 1); share = clamp((x - b.left) / b.width) }
  const grow = n => { big = big === n.id ? null : n.id; show() }

  function build() {
    body.replaceChildren()
    let cluster
    rows = s.nodes.map(n => {
      if (n.cluster !== cluster) { cluster = n.cluster; el(`<section class="ra-set"><h2>${esc(cap(cluster) || 'On their own')}</h2></section>`, body) }
      const r = el(`<div class="ra-row" role="button" tabindex="0"><p>${esc(n.name)}</p></div>`, body.lastElementChild), view = Array(POINTS).fill(0)
      dots(r, (g, w, h) => { const v = value(n), p = big === n.id ? 5 : 3; if (v !== null) digits(g, String(Math.round(v)), 0, (h - p * 7) / 2, p, v >= HOT ? BAD : share === null ? SYS : YOU, .12) }, 'ra-num')
      dots(r, (g, w, h) => {
        const p = 5, cols = Math.floor(w / p), lines = Math.max(4, Math.floor(h / p)), x0 = w - cols * p, cur = share === null ? cols - 1 : Math.round(share * (cols - 1))
        view.forEach((v, i) => { view[i] += ((n[kind][i] ?? 0) - v) * (calm ? 1 : .16) })
        for (let c = 0; c < cols; c++) {
          const f = c / (cols - 1) * (POINTS - 1), i = Math.floor(f), v = (view[i] + ((view[i + 1] ?? view[i]) - view[i]) * (f - i)) / 100 * lines
          for (let r = 0; r < lines; r++) {
            const on = clamp(v - r + .35), hot = r / lines >= .8, here = c === cur
            dot(g, x0 + c * p + 2.5, h - r * p - 3, on > .3 ? 1.2 + on * .8 : .7, on > .3 ? here ? YOU : hot ? BAD : SYS : here && share !== null ? YOU : DIM, on > .3 ? here ? 1 : share !== null && c > cur ? .3 : .45 + .4 * r / lines : here && share !== null ? .6 : .25)
          }
        }
      }, 'ra-chart')
      drag(r, {
        slop: 3, start: i => { if (Math.abs(i.dy) > Math.abs(i.dx) || i.x < r.querySelector('.ra-chart').getBoundingClientRect().left - 20) return false; scrub(i.x) },
        move: i => scrub(i.x), end: () => { share = null }, tap: () => grow(n),
      })
      r.onkeydown = e => {
        if (e.key === ' ' || e.key === 'Enter') { e.preventDefault(); grow(n) }
        const d = { ArrowLeft: -1, ArrowRight: 1 }[e.key]
        if (d) { share = clamp((share ?? 1) + d / 48); if (share === 1) share = null }
      }
      r.onblur = () => { share = null }
      return [n, r]
    })
  }
  function show() {
    const next = s.nodes.map(n => n.id).join()
    if (next !== sign) { sign = next; build() }
    segs.forEach((b, i) => b.setAttribute('aria-pressed', kinds[i] === kind))
    for (const [n, r] of rows) {
      r.classList.toggle('big', big === n.id)
      r.setAttribute('aria-label', `${n.name}, ${kind === 'cpu' ? 'CPU' : kind} ${whole(n.now[kind]) || 'unknown'}`)
      r.setAttribute('aria-expanded', big === n.id)
    }
    for (const set of body.children) set.style.flexGrow = set.children.length - 1 + (set.querySelector('.big') ? 2.4 : 0)
  }
  s.on(show); show()
}

/* Scope: the few problems behind many alerts, each with its picture. */
const SNOOZE = [0, 1, 2, 4, 8, 24, 48, 72, 168]
const caption = (g, text, x, y) => { g.globalAlpha = 1; g.fillStyle = '#c4c7cd'; g.font = '500 12px DotSans'; g.textAlign = 'center'; g.fillText(text, x, y) }
const PICTURES = {
  bars({ bars }, g, w, h, now, k) {
    const p = w > 600 ? 9 : 6, each = w / bars.length, cols = Math.max(2, Math.min(8, Math.floor((each - 14) / p))), rows = Math.floor((h - 26) / p)
    bars.forEach(([name, v], i) => {
      const x0 = each * (i + .5) - (cols - 1) * p / 2, fill = v / 100 * rows * ease(clamp(k * 1.6 - i * .06))
      for (let r = 0; r < rows; r++) for (let c = 0; c < cols; c++) { const on = clamp(fill - r), hot = v >= HOT; dot(g, x0 + c * p, h - 26 - r * p, on > .3 ? p * .36 : 1, on > .3 ? hot ? BAD : SYS : DIM, on > .3 ? hot && r / rows > .8 ? 1 : .6 : .35) }
      caption(g, name.length * 7 > each ? `${name.slice(0, Math.floor(each / 7) - 1)}…` : name, each * (i + .5), h - 6)
    })
  },
  crash({ count }, g, w, h, now, k, fixed) {
    const p = w > 600 ? 10 : 7, t = String(count), P = Math.min(w > 600 ? 11 : 7, w / (t.length * 6)), mid = h - 40, cols = Math.floor(w / p)
    digits(g, t, (w - digitsWidth(t, P)) / 2, Math.max(6, h * .14), P, fixed ? SYS : BAD, .09)
    for (let i = 0; i < cols; i++) {
      const u = ((i / cols - (calm ? 0 : now / 4200)) % 1 + 1) % 1, alive = fixed || u < .55, q = (i + Math.floor(calm ? 0 : -now / 4200 * cols)) % 11, y = alive ? [0, 0, -1, -3, 2, 0, 0, 0, 0, 0, 0][(q + 11) % 11] : 0
      dot(g, i * p + p / 2, mid + y * p, alive ? 2.8 : 1.1, alive ? SYS : DIM, alive ? .9 : .5)
      if (!fixed && Math.abs(u - .55) < .5 / cols) dot(g, i * p + p / 2, mid, 5, BAD)
    }
  },
  /* The rings show how full it is. Each moon is a disk, red when it is down. */
  ceph({ sets }, g, w, h, now, k) {
    const R = Math.min(h / 2 - 22, w / sets.length / 2 - 18), m = 48
    sets.forEach(({ name, osds, used }, i) => {
      const x = w * (i + .5) / sets.length, y = h / 2 - 8
      for (let ring = 0; ring < 3; ring++) for (let j = 0; j < m; j++) { const q = j / m * 6.283 - 1.571, on = j / m < (used ?? 0) * ease(k); dot(g, x + Math.cos(q) * (R - ring * 7), y + Math.sin(q) * (R - ring * 7), on ? 2.2 : 1, on ? SYS : DIM, on ? .8 : .35) }
      osds.forEach((up, j) => { const q = j / osds.length * 6.283 + (calm ? 0 : now / 6000); dot(g, x + Math.cos(q) * R * .36, y + Math.sin(q) * R * .36, R * Math.min(.13, .6 / osds.length), up ? YOU : BAD) })
      caption(g, used === null ? name : `${name}, ${Math.round(used * 100)}% full`, x, h - 6)
    })
  },
  since({ n, unit }, g, w, h) {
    const t = String(n), P = Math.min(w > 600 ? 14 : 10, (h - 44) / 8)
    digits(g, t, (w - digitsWidth(t, P)) / 2, (h - 30 - P * 7) / 2, P, BAD, .09)
    caption(g, `${unit}${n === 1 ? '' : 's'} so far`, w / 2, h - 8)
  },
}
const left = until => nap((until - Date.now()) / 36e5)

function scope(app, s) {
  let key = s.focus?.cause, begun = performance.now(), slide = null, rows, was = []
  const top = el('<header class="cs-top"><p></p></header>', app), body = el('<div class="cs-body"><div class="cs-pic"></div><p class="cs-text" aria-live="polite"></p><ul></ul></div>', app), [pic, text, ul] = body.children
  const loud = () => s.causes.filter(c => !c.until && !c.fixed)
  const order = () => slide ? was : [...s.causes].sort((a, b) => !!(a.until || a.fixed) - !!(b.until || b.fixed))
  const now = () => s.causes.find(c => c.key === key)
  top.prepend(dots(top, (g, w, h) => { if (s.ready) digits(g, String(loud().length), 0, 0, Math.min(8, h / 7), YOU, 0) }, 'cs-num'))
  dots(pic, (g, w, h, t) => { const c = now(); if (c) PICTURES[c.pic.type](c.pic, g, w, h, t, clamp((t - begun) / 700), c.fixed) })
  const choose = next => { if (next !== key) { key = next; begun = performance.now(); show() } }
  const spot = c => { const h = (c.until - Date.now()) / 36e5, i = c.until ? SNOOZE.findIndex(v => v >= h - .02) : 0; return i < 0 ? 8 : i }
  const draw = keyed(ul, ({ key: mine, title }) => {
    const n = el(`<li class="cs-row sc-row" tabindex="0"><div class="cs-line"><span class="name"></span><output></output></div><div class="sc-more"><div class="sc-track" role="slider" tabindex="0" aria-label="Snooze ${esc(title)}" aria-valuemin="0" aria-valuemax="8"></div><button class="act">Restart</button></div></li>`)
    const track = n.querySelector('.sc-track'), cause = () => s.causes.find(c => c.key === mine)
    dots(track, (g, w, h) => { const c = cause(); if (c) level(g, w, h, 7, (slide?.key === mine ? slide.i : spot(c)) / 8, slide?.key === mine ? YOU : SYS, .34) })
    n.onclick = e => { if (!e.target.closest('button')) choose(mine) }
    n.onfocus = () => choose(mine)
    const go = i => { const b = track.getBoundingClientRect(); slide = { key: mine, i: Math.round(clamp((i.x - b.left) / b.width) * 8) }; show() }
    const end = (_, cancelled) => { const v = slide; slide = null; if (v && !cancelled && cause()) s.snooze(cause(), SNOOZE[v.i], left); show() }
    drag(track, { slop: 2, start: go, move: go, end, tap: i => { go(i); end() } })
    n.onkeydown = e => {
      const v = { ArrowDown: 1, ArrowUp: -1 }[e.key], d = { ArrowRight: 1, ArrowLeft: -1 }[e.key], c = cause()
      if (v) { e.preventDefault(); const l = order(), next = l[l.findIndex(c => c.key === mine) + v]; if (next) rows.get(next.key).focus() }
      if (d && c) { s.snooze(c, SNOOZE[clamp(spot(c) + d, 0, 8)], left); n.focus() }
    }
    n.querySelector('.act').onclick = () => { begun = performance.now(); s.restart(cause().restart) }
    return n
  }, (n, c) => {
    n.classList.toggle('on', c.key === key)
    n.classList.toggle('rest', !!(c.until || c.fixed))
    n.querySelector('.act').hidden = !c.restart || c.fixed
    n.querySelector('.name').textContent = c.title
    const moving = slide?.key === c.key, v = moving ? SNOOZE[slide.i] : 0
    n.querySelector('.sc-track').setAttribute('aria-valuenow', moving ? slide.i : spot(c))
    n.querySelector('.sc-track').setAttribute('aria-valuetext', c.until ? `Snoozed ${left(c.until)}` : 'Not snoozed')
    n.querySelector('output').textContent = moving ? v ? `Snooze ${nap(v)}` : 'Not snoozed' : c.until ? `Snoozed ${left(c.until)}` : c.fixed ? 'Restarting' : times(c.count, 'alert')
  })
  function show() {
    if (s.focus?.cause && s.causes.some(c => c.key === s.focus.cause)) { key = s.focus.cause; s.focus = null }
    if (s.ready && !now()) { key = order()[0]?.key; begun = performance.now() }
    was = order()
    rows = draw(was.map(c => ({ ...c, id: c.key })))
    const live = loud(), c = now()
    top.querySelector('p').innerHTML = !s.ready ? '' : live.length ? `<b>${live.length === 1 ? 'problem' : 'problems'}</b><br>behind ${times(live.reduce((n, c) => n + c.count, 0), 'alert')}` : '<b>problems</b><br>Everything is quiet'
    text.textContent = !c ? s.ready ? 'No alerts are firing.' : '' : c.fixed ? 'Starting again with fresh pods.' : c.text
  }
  s.on(show); show()
}

export default [
  { name: 'Worlds', run: worlds, icon: '<circle cx="512" cy="512" r="190" fill="#faf5eb"/><circle cx="512" cy="512" r="318" fill="none" stroke="#797d85" stroke-width="40"/><circle cx="737" cy="287" r="92" fill="#000"/><circle cx="737" cy="287" r="68" fill="#b3c7e6"/>' },
  { name: 'Rack', run: rack, icon: '<rect x="212" y="222" width="600" height="156" rx="48" fill="#faf5eb"/><circle cx="308" cy="300" r="34" fill="#000"/><rect x="212" y="434" width="600" height="156" rx="48" fill="#b3c7e6"/><circle cx="308" cy="512" r="34" fill="#000"/><rect x="212" y="646" width="600" height="156" rx="48" fill="#b3c7e6"/><circle cx="308" cy="724" r="34" fill="#000"/>' },
  { name: 'Scope', run: scope, icon: '<circle cx="300" cy="320" r="92" fill="#ff7a69"/><rect x="452" y="266" width="360" height="108" rx="54" fill="#faf5eb"/><circle cx="300" cy="544" r="56" fill="#b3c7e6"/><rect x="452" y="516" width="290" height="56" rx="28" fill="#797d85"/><circle cx="300" cy="730" r="56" fill="#b3c7e6"/><rect x="452" y="702" width="220" height="56" rx="28" fill="#797d85"/>' },
]
