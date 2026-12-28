import { BAD, DIM, SYS, YOU, calm, clamp, dot, dots, drag, el, esc, keyed } from 'shell:dots'
import { boxOf, createScene, footprint, pullApart, sameShape } from 'shell:geometry'
import { label, mm, plural, sizeText } from './faktory.js'

const BED = 256
const head = (app, cls = '') => {
  const node = el(`<header class="fk-head ${cls}"><div><p class="fk-model"></p><h1></h1></div></header>`, app), [sub, title] = node.firstElementChild.children
  return { node, sub, title }
}
const lookFrom = parts => { const { min, max } = boxOf(parts); return max[0] - min[0] < max[2] - min[2] ? 1 : .7 }

function orbit(S, { pull, end, tap } = {}) {
  let y, p
  drag(S.canvas, {
    start: () => { y = S.yaw; p = S.pitch; S.spin = 0 },
    move: i => { S.yaw = y - i.dx * .009; if (pull) pull(i); else S.pitch = clamp(p + i.dy * .007, -.5, 1.45); S.touch() },
    end, tap,
  })
  S.canvas.addEventListener('wheel', e => { e.preventDefault(); S.zoom = clamp(S.zoom * Math.exp(-e.deltaY * .0012), .6, 6); S.touch() }, { passive: false })
  // Two fingers zoom.
  const down = new Map()
  let apart, zoom
  const gap = () => { const [a, b] = [...down.values()]; return Math.hypot(a.x - b.x, a.y - b.y) }
  S.canvas.addEventListener('pointerdown', e => { down.set(e.pointerId, { x: e.clientX, y: e.clientY }); if (down.size === 2) { apart = gap(); zoom = S.zoom } })
  S.canvas.addEventListener('pointermove', e => { if (!down.has(e.pointerId)) return; down.set(e.pointerId, { x: e.clientX, y: e.clientY }); if (down.size === 2) { S.zoom = clamp(zoom * gap() / apart, .6, 6); S.touch() } })
  for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) S.canvas.addEventListener(type, e => down.delete(e.pointerId))
}

/* A dragged control: pointer, tap and arrow keys give a share from 0 to 1. */
function slider(parent, cls, name, { max = 100, get, set, step = .01, inset = 0 }) {
  const node = el(`<div class="${cls}" role="slider" tabindex="0" aria-label="${name}" aria-valuemin="0" aria-valuemax="${max}"></div>`, parent)
  const seek = i => { const b = node.getBoundingClientRect(); set(clamp((i.x - b.left - inset) / (b.width - 2 * inset))) }
  drag(node, { start: seek, move: seek, tap: seek, slop: 2 })
  node.onkeydown = e => { const d = { ArrowLeft: -1, ArrowRight: 1 }[e.key]; if (d) { e.preventDefault(); set(clamp(get() + d * (typeof step === 'function' ? step() : step))) } }
  return node
}
/* Stops on a dotted line, for steps and pages. */
function rail(parent, name, { count, at, go, bad = () => false, busy = () => false }) {
  const last = () => Math.max(0, count() - 1)
  const node = slider(parent, 'fb-line', name, { get: () => last() ? at() / last() : 0, set: v => go(Math.round(v * last())), step: () => 1 / Math.max(1, last()), inset: 20 })
  dots(node, (g, w, h, now) => {
    const n = last(), x = i => n ? 20 + i / n * (w - 40) : w / 2, r = Math.min(4.5, (w - 40) / Math.max(1, n) / 3)
    if (!count()) return
    if (n) for (let q = 20; q <= w - 20; q += 6) dot(g, q, h / 2, 1.3, q <= x(at()) ? YOU : DIM, q <= x(at()) ? .9 : .5)
    for (let i = 0; i <= n; i++) { dot(g, x(i), h / 2, r * 2, '#000'); dot(g, x(i), h / 2, i === at() ? 7.5 : r, bad(i) ? BAD : i <= at() ? YOU : DIM) }
    if (busy() && !calm) for (let i = 0; i < 10; i++) { const a = now / 300 + i * .628; dot(g, x(n) + Math.cos(a) * 14, h / 2 + Math.sin(a) * 14, 1.4, SYS, i / 10) }
  })
  return (text) => { node.hidden = count() < 2; node.setAttribute('aria-valuemax', last()); node.setAttribute('aria-valuenow', at()); node.setAttribute('aria-valuetext', text) }
}

/* Bench: watch a part being made, step back, and point at what to change. */
function bench(app, s) {
  app.classList.add('fb')
  const { sub, title } = head(app), stage = el('<div class="fk-stage"></div>', app)
  const S = createScene(stage, { yaw: .75, pitch: .5, fit: .96 }), tag = el('<output class="fk-tag" hidden></output>', stage)
  const side = el('<div class="fb-side"><div class="fb-say"><p></p><code hidden></code><button class="plain" hidden></button></div><ol></ol></div>', app), [say, list] = side.children, [more, code, waiting] = say.children
  const ask = el('<form class="adder"><button type="button" class="fb-chip" hidden></button><input aria-label="What should change?" placeholder="What should change?" autocomplete="off" maxlength="2000" enterkeyhint="send"></form>', app), [chip, input] = ask.children
  let model, steps = [], saved = null, at = null, sel = null, drawn = null, turn = 0, gone = false
  const place = () => { const i = steps.findIndex(t => t.id === at); return i < 0 ? steps.length - 1 : i }
  const shape = i => steps.slice(0, i + 1).findLast(t => t.outputs?.length)
  const go = i => { const t = steps[clamp(i, 0, steps.length - 1)]; if (!t || i === place()) return; at = t === steps.at(-1) ? null : t.id; draw() }
  const rows = keyed(list, () => el('<li><button><i></i><span></span></button></li>'), (n, t) => {
    const b = n.firstElementChild
    b.lastElementChild.textContent = t.text
    b.className = `${t === steps[place()] ? 'on' : ''} ${t.fail ? 'bad' : ''}`
    b.onclick = () => go(steps.indexOf(t))
  })
  const line = rail(side, 'Steps', { count: () => steps.length, at: place, go, bad: i => steps[i].fail, busy: () => steps.at(-1)?.building })

  function point(id) {
    sel = id && S.parts[id] ? id : null
    chip.hidden = tag.hidden = !sel
    if (sel) { chip.textContent = label(sel); tag.textContent = `${label(sel)}  ${sizeText(S.parts[sel].part.size)}` }
    input.placeholder = sel ? `Change the ${label(sel).toLowerCase()}` : 'What should change?'
    tone()
  }
  function tone() {
    for (const p of Object.values(S.parts)) p.tone = sel === p.id ? 'you' : sel ? 'dim' : p.fresh ? 'sys' : 'rest'
    S.touch()
  }
  async function picture(i) {
    const step = shape(i), uri = step?.outputs.find(o => o.primary)?.uri ?? null
    if (uri === drawn) return
    const mine = ++turn
    drawn = uri
    gone = false
    if (!uri) { S.set({}); return point(null) }
    try {
      const before = steps.slice(0, steps.indexOf(step)).findLast(t => t.outputs?.length)
      const [parts, prior] = await Promise.all([s.parts(step.outputs), before ? s.parts(before.outputs).catch(() => null) : null])
      if (mine !== turn) return
      const here = Object.fromEntries(Object.values(S.parts).map(p => [p.id, p.part])), first = !Object.keys(here).length, same = (all, p) => Object.values(all ?? {}).some(q => sameShape(q, p))
      S.set(parts, Object.fromEntries(Object.entries(parts).map(([id, p]) => [id, { form: same(here, p) || calm ? 1 : 0 }])))
      if (first) { S.yaw = lookFrom(parts); S.snap() }
      const kept = Object.values(parts).some(p => same(prior, p))
      for (const p of Object.values(S.parts)) { p.form = 1; p.fresh = kept && !same(prior, p.part) }
      point(sel)
    } catch {
      if (mine !== turn) return
      gone = true
      S.set({})
      point(null)
      draw()
    }
  }
  function draw() {
    const i = place(), t = steps[i]
    sub.textContent = s.nameOf(model)
    title.textContent = t ? t.text : s.ready ? 'Nothing here yet' : 'Opening the bench'
    title.classList.toggle('bad', !!t?.fail)
    more.textContent = !t ? s.ready ? 'Nothing has been built for this one yet.' : '' : gone && !t.fail ? 'The shape of this step is no longer kept.' : t.more
    code.textContent = t?.code ?? ''
    code.hidden = !t?.code
    waiting.hidden = !s.requests.length
    waiting.textContent = `${plural(s.requests.length, 'change')} asked for`
    ask.hidden = !s.model(model)
    line(t?.text ?? '')
    rows(steps)
    if (t) void picture(i)
  }
  function update() {
    if (model !== s.id) { model = s.id; at = null; saved = null; drawn = null; turn++; S.set({}); point(null) }
    if (s.steps.length) steps = s.steps
    else {
      steps = saved ? [saved] : []
      const mine = model
      if (mine) s.latest(mine).then(o => {
        if (mine !== s.id || s.steps.length || !o.outputs.length || saved?.outputs === o.outputs) return
        saved = { id: 'saved', text: 'As saved', more: 'Nothing is being built right now. Tap a part and say what to change.', outputs: o.outputs }
        steps = [saved]
        draw()
      }).catch(() => {})
    }
    draw()
  }
  S.after = () => {
    if (!sel || !S.parts[sel]) return
    const q = S.project(sel), w = tag.offsetWidth / 2 + 8
    tag.style.transform = `translate(${clamp(q.x, w, Math.max(w, stage.clientWidth - w))}px, ${clamp(q.y, 24, stage.clientHeight - 24)}px) translate(-50%, -50%)`
  }
  waiting.onclick = () => s.more()
  chip.onclick = () => point(null)
  orbit(S, { tap: i => { const hit = S.pick(i.x, i.y); point(hit && hit.id !== sel ? hit.id : null) } })
  ask.onsubmit = async e => {
    e.preventDefault()
    const text = input.value.trim(), id = model, part = sel
    if (!text || input.readOnly) return
    input.readOnly = true
    try {
      const linked = !!s.session?.link
      const request = linked ? await s.tell(text, s.looking(part)) : await s.ask(id, text, part)
      input.value = ''
      input.blur()
      point(null)
      if (!linked) s.toast(`Asked for on ${s.nameOf(id)}`, request && (() => s.unask(id, request).catch(error => s.toast(error.message))))
    } catch (error) { s.toast(error.message) }
    input.readOnly = false
  }
  s.on(update)
  update()
}

/* Shelf: every model as an object, and the way into each one. */
const COUNT = ['No', 'One', 'Two', 'Three', 'Four', 'Five', 'Six', 'Seven', 'Eight', 'Nine', 'Ten', 'Eleven', 'Twelve']
const making = m => ['PENDING', 'RENDERING'].includes(m.render_state)
export function wall(app, s) {
  app.classList.add('fs')
  const { sub, title } = head(app), wall = el('<div class="fs-wall"></div>', app)

  /* Pictures load one at a time, and only for tiles on screen. */
  const queue = []
  let loading = false
  async function next() {
    if (loading) return
    loading = true
    while (queue.length && app.isConnected) await queue.shift()()
    loading = false
  }
  const seen = new IntersectionObserver(list => { for (const e of list) if (e.isIntersecting) { e.target.near = true; load(e.target) } })
  function load(tile) {
    if (s.flat || !tile.near || !tile.outputs?.length || tile.asked === tile.revision) return
    tile.asked = tile.revision
    queue.push(async () => {
      const { revision } = tile
      const paint = parts => {
        if (tile.revision !== revision || !tile.isConnected) return
        tile.scene ??= createScene(tile.querySelector('.fk-stage'), { pitch: .42, fit: .98 })
        tile.scene.canvas.style.pointerEvents = 'none'
        tile.scene.set(parts)
        tile.turned = tile.scene.yaw = lookFrom(parts)
        tile.scene.snap()
        tile.count = Object.keys(parts).length
        tile.words()
      }
      try { paint(await s.parts(tile.outputs, paint)) } catch { tile.asked = null }
    })
    void next()
  }
  const tiles = keyed(wall, m => {
    const b = el('<button class="fs-tile"><span class="fk-stage"></span><span class="fs-what"><b></b><small></small></span></button>')
    b.onpointerenter = () => { if (b.scene && !calm) { b.scene.spin = .5; b.scene.touch() } }
    b.onpointerleave = () => { if (b.scene) { b.scene.spin = 0; b.scene.yaw = b.turned; b.scene.touch() } }
    b.onclick = () => s.open(m.id)
    seen.observe(b)
    return b
  }, (b, m) => {
    b.revision = m.current_successful_source_revision
    b.outputs = s.cover(m)
    b.words = () => {
      const small = b.querySelector('small'), bad = m.render_state === 'FAILED', w = s.workOn(m.id)
      b.querySelector('b').textContent = m.name
      small.textContent = bad ? 'Last build failed' : making(m) || w?.state === 'building' ? 'Building' : w?.draft ? 'Being worked on' : b.count ? plural(b.count, 'part') : ''
      small.classList.toggle('bad', bad)
    }
    b.words()
    load(b)
  })

  let placed = false
  wall.onscroll = () => { s.keep(wall.scrollTop) }
  s.on(update)
  function update() {
    const list = s.shelf, n = list.length, bad = s.models.filter(m => m.render_state === 'FAILED').length
    tiles(list)
    title.textContent = !s.ready ? 'Opening the shelf' : n ? `${COUNT[n] ?? n} model${n === 1 ? '' : 's'}` : 'No models yet'
    sub.textContent = !s.ready ? '' : !n ? 'Ask for one and it appears here' : bad ? `${bad} did not build` : s.models.some(making) ? 'One is being built' : 'Everything builds'
    if (n && !placed) { placed = true; wall.scrollTop = s.scroll }
  }
  update()
}

/* Parts: pull a model apart, then lay a part on the printer. */
function parts(app, s) {
  app.classList.add('fs')
  const { sub, title } = head(app), page = el('<div class="fs-open"><div class="fk-stage"></div><div class="fs-low"></div></div>', app), [stage, low] = page.children
  let S, parts = {}, away = {}, o = null, part = null, trouble = '', turn = 0, painted

  async function enter(id, version) {
    const mine = ++turn
    part = null; o = null; parts = {}; trouble = ''
    if (!S) {
      S = createScene(stage, { fit: .96 })
      let from
      stage.addEventListener('pointerdown', () => { from = S.pull }, true)
      orbit(S, { pull: i => { if (!part) S.pull = clamp(from - i.dy / 260) }, end: () => draw(), tap: i => { const hit = S.pick(i.x, i.y); choose(hit && hit.id !== part ? hit.id : null) } })
    }
    S.set({})
    draw()
    const place = (next, quick) => {
      if (mine !== turn) return
      parts = next
      away = pullApart(parts)
      S.set(parts, Object.fromEntries(Object.keys(parts).map(id => [id, { away: away[id], form: quick || calm ? 1 : 0 }])))
      for (const p of Object.values(S.parts)) p.form = 1
      if (!quick) { Object.assign(S, { yaw: lookFrom(parts), pitch: .42, pull: 0, zoom: 1 }); S.snap() }
      choose(parts[part] ? part : null)
      if (Object.keys(parts).length > 1) setTimeout(() => { if (mine === turn && !part && !S.pull) { S.pull = .55; S.touch(); draw() } }, quick ? 200 : 1500)
    }
    try {
      const found = await s.latest(id)
      if (mine !== turn) return
      o = found
      if (!o.outputs.length) { trouble = 'No finished build yet'; return draw() }
      place(await s.parts(o.outputs, better => place(better, true)))
    } catch { if (mine === turn) { trouble = 'Could not open this one'; draw() } }
  }
  function choose(id) {
    part = id
    for (const p of Object.values(S.parts)) p.tone = id ? p.id === id ? 'you' : 'dim' : 'rest'
    if (id && parts[id] && !S.pull) S.pull = .7
    S.touch()
    draw()
  }
  const printed = id => o?.outputs.find(v => v.id === id && v.print)
  function draw() {
    const m = s.model(s.id)
    const n = Object.keys(parts).length
    title.textContent = part ? label(part) : s.nameOf(s.id)
    sub.textContent = part ? m?.name : trouble || (s.version ? `Version ${s.version}` : m?.render_state === 'FAILED' ? 'The newest change did not build. This is the last good one.' : n ? plural(n, 'part') : 'Loading')
    const key = `${s.id} ${s.version} ${part} ${Object.keys(parts)} ${!!o}`
    if (key === painted) return
    painted = key
    low.replaceChildren()
    if (!n) return
    if (part) return void detail()
    if (n > 1) {
      const track = slider(low, 'fs-pull', 'Pull apart', { get: () => S.pull, step: .1, set: v => { S.pull = v; S.touch() } })
      dots(track, (g, w, h) => {
        track.setAttribute('aria-valuenow', Math.round(S.pull * 100))
        const each = w / n, high = Math.min(9, each / 3)
        for (let i = 0; i < n; i++) {
          const gap = Math.min(each * .5, 2 + S.pull * each * .5)
          for (let x = i * each + gap / 2 + 3; x < (i + 1) * each - gap / 2; x += 6) for (let y = h / 2 - 9; y <= h / 2 + 9; y += 6) dot(g, x, y, Math.min(2, high), S.pull ? YOU : DIM, S.pull ? 1 : .6)
        }
      })
    }
    const list = el('<div class="fs-parts"></div>', low), extra = o.outputs.filter(v => v.print && !parts[v.id])
    for (const id of [...Object.keys(parts), ...extra.map(v => v.id)]) el(`<button>${esc(label(id))}${printed(id) ? '<i></i>' : ''}</button>`, list).onclick = () => choose(id)
  }
  async function detail() {
    const id = part, output = printed(id)
    const box = el('<div class="fs-bed"><div></div><section><p></p><p class="dim"></p></section></div>', low), [plate, words] = box.children
    const all = () => { el('<button class="plain">All parts</button>', words).onclick = () => choose(null) }
    let shape = parts[id] && { [id]: parts[id] }
    // The printed file can lie differently from the part in the model.
    if (output) shape = await s.shape(output).catch(() => shape)
    if (!box.isConnected || !shape) return
    const { min, max } = boxOf(shape), [w, h, d] = max.map((v, i) => v - min[i]), fits = Math.max(w, h, d) <= BED
    words.children[0].innerHTML = `${mm(w)} × ${mm(d)} mm<br>${mm(h)} mm tall`
    words.children[1].textContent = !output ? 'Not a printed part' : fits ? 'Fits your X1C' : 'Too big for your X1C'
    const bed = output && fits ? BED : Math.max(w, d) * 1.15, f = footprint(shape, bed / 40), ox = Math.floor((40 - f.w) / 2), oy = Math.floor((40 - f.h) / 2)
    let since
    dots(plate, (g, W, H, now) => {
      since ??= now
      const p = Math.min(W, H) / 40, x0 = (W - 40 * p) / 2, reach = (now - since) / 14
      for (let y = 0; y < 40; y++) for (let x = 0; x < 40; x++) {
        const on = y >= oy && y < oy + f.h && x >= ox && x < ox + f.w && f.on[(y - oy) * f.w + x - ox] && (calm || x + y < reach)
        dot(g, x0 + (x + .5) * p, (y + .5) * p, p * (on ? .42 : .17), on ? YOU : DIM, on ? 1 : .5)
      }
    })
    if (output) {
      const get = el('<a class="act" target="_blank" rel="noopener noreferrer" aria-disabled="true">Download STL</a>', words)
      // Links last a few minutes, so replace them while this part is open.
      const renew = async () => {
        if (!get.isConnected) return
        try { get.href = (await s.print(output.print)).url; get.removeAttribute('aria-disabled') } catch { get.removeAttribute('href'); get.setAttribute('aria-disabled', 'true') }
        setTimeout(renew, 200000)
      }
      void renew()
    }
    all()
  }
  let was
  s.on(update)
  function update() {
    const now = s.ready && `${s.id} ${s.version} ${s.model(s.id)?.current_successful_source_revision}`
    if (now && now !== was) { was = now; painted = null; void enter(s.id, s.version) }
    draw()
  }
  update()
}

/* Section: cut through the real thing and measure it. */
const AXIS = { x: ['Side to side', 0], z: ['Front to back', 2], y: ['Top to bottom', 1] }
function section(app, s) {
  app.classList.add('fc')
  const { node, sub, title } = head(app, 'fs-head'), turnTo = el('<button class="plain"></button>', node), stage = el('<div class="fk-stage"></div>', app)
  const S = createScene(stage, { yaw: .95, pitch: .3, fit: .98 }), off = new Set(), N = 60, sum = new Float32Array(N)
  let parts = {}, box = boxOf({}), pts = [], cut = .56, axis = 'x', was, turn = 0, words = 'Loading'
  const low = el('<div class="fc-low"></div>', app), i = () => AXIS[axis][1], long = () => box.max[i()] - box.min[i()]
  const strip = slider(low, 'fc-cut', 'Cut position', { get: () => cut, set: v => { cut = Math.max(.02, v); pts = []; aim(); draw() } }), keys = el('<div class="fs-parts"></div>', low)
  dots(stage, (g, w, h) => {
    if (!pts.length) return
    const q = pts.map(p => S.project(p.id, p.point))
    if (q[1]) {
      const n = Math.max(1, Math.round(Math.hypot(q[1].x - q[0].x, q[1].y - q[0].y) / 7))
      for (let k = 0; k <= n; k++) { const x = q[0].x + (q[1].x - q[0].x) * k / n, y = q[0].y + (q[1].y - q[0].y) * k / n; dot(g, x, y, 3.2, '#000'); dot(g, x, y, 2, BAD) }
    }
    for (const a of q) { dot(g, a.x, a.y, 9, '#000'); dot(g, a.x, a.y, 6.5, BAD); dot(g, a.x, a.y, 2.5, '#000') }
  }, 'fc-over')
  dots(strip, (g, w, h) => {
    if (!Object.keys(parts).length) return
    const p = w / N, rows = Math.floor(h / p), x = cut * w
    for (let c = 0; c < N; c++) {
      const on = (c + .5) / N <= cut, tall = Math.max(1, Math.round(sum[c] * rows))
      for (let r = 0; r < rows; r++) { const lit = r < tall; dot(g, (c + .5) * p, h - (r + .5) * p, p * (lit ? .38 : .15), lit && on ? YOU : DIM, lit ? on ? 1 : .55 : .35) }
    }
    g.globalAlpha = 1
    g.fillStyle = '#000'; g.fillRect(x - 3, 0, 6, h)
    g.fillStyle = BAD; g.fillRect(x - 1.5, 0, 3, h)
  })
  function aim() {
    const max = [...box.max]
    max[i()] = box.min[i()] + long() * Math.max(.3, cut)
    Object.assign(S, { cut, axis, frame: { min: box.min, max } })
    S.touch()
  }
  /* How much surface sits at each place along the cut. */
  function weigh() {
    sum.fill(0)
    for (const p of Object.values(parts)) if (!off.has(p.id)) for (let k = i(); k < p.points.length; k += 3) sum[clamp(Math.floor((p.points[k] - box.min[i()]) / (long() || 1) * N), 0, N - 1)] += Math.sqrt(p.area)
    const most = Math.max(...sum) || 1
    sum.forEach((v, k) => { sum[k] = v / most })
  }
  function draw() {
    const any = Object.keys(parts).length > 0, at = Math.round(cut * long())
    turnTo.hidden = !any
    turnTo.textContent = AXIS[axis][0]
    sub.textContent = s.nameOf(s.id) || 'Section'
    if (!any) title.textContent = words
    else if (pts.length === 2) {
      const [a, b] = pts.map(p => p.point), [from, to] = pts.map(p => label(p.id))
      title.textContent = `${Math.hypot(...a.map((v, k) => v - b[k])).toFixed(1)} mm${from === to ? '' : ` from ${from.toLowerCase()} to ${to.toLowerCase()}`}`
    } else title.textContent = pts.length ? 'Tap the other end' : `Cut at ${at} mm`
    strip.setAttribute('aria-valuenow', Math.round(cut * 100))
    strip.setAttribute('aria-valuetext', `${at} mm`)
  }
  function use(next) {
    parts = next
    box = boxOf(parts)
    pts = []
    off.clear()
    S.set(parts)
    aim()
    S.snap()
    weigh()
    keys.replaceChildren()
    if (Object.keys(parts).length > 1) for (const id of Object.keys(parts)) {
      const b = el(`<button aria-pressed="true">${esc(label(id))}</button>`, keys)
      b.onclick = () => {
        if (!off.delete(id)) off.add(id)
        S.parts[id].form = off.has(id) ? 0 : 1
        pts = pts.filter(p => !off.has(p.id))
        b.setAttribute('aria-pressed', !off.has(id))
        weigh()
        S.touch()
        draw()
      }
    }
    draw()
  }
  turnTo.onclick = () => {
    const names = Object.keys(AXIS)
    axis = names[(names.indexOf(axis) + 1) % names.length]
    pts = []
    S.yaw = axis === 'x' ? .95 : .5
    S.pitch = axis === 'y' ? .85 : .3
    aim(); weigh(); draw()
  }
  orbit(S, { tap: v => { const hit = S.pick(v.x, v.y); pts = !hit ? [] : pts.length === 1 ? [pts[0], hit] : [hit]; draw() } })
  s.on(update)
  function update() {
    const id = s.id, now = `${id} ${s.version} ${s.model(id)?.current_successful_source_revision ?? s.steps.length}`
    if (!s.ready) return draw()
    if (now !== was) {
      const mine = ++turn
      was = now
      words = id ? 'Loading' : 'Nothing to cut yet'
      use({})
      if (id) s.latest(id).then(async o => {
        if (!o.outputs.length) { words = 'No finished build yet'; return mine === turn && draw() }
        const parts = await s.parts(o.outputs, better => { if (mine === turn) use(better) })
        if (mine === turn) use(parts)
      }).catch(() => { if (mine === turn) { was = null; words = 'Could not open this one'; draw() } })
    }
    draw()
  }
  update()
}

/* Sheets: building instructions first, then the drawings. */
function sheets(app, s) {
  app.classList.add('fn')
  const { sub, title } = head(app), scroller = el('<div class="fn-pages"></div>', app), low = el('<div class="fn-low"></div>', app)
  let pages = [], at = 0, was, turn = 0, words = 'Loading'
  const line = rail(low, 'Pages', { count: () => pages.length, at: () => at, go: i => scroller.children[i]?.scrollIntoView({ behavior: calm ? 'auto' : 'smooth', inline: 'start', block: 'nearest' }) })
  function draw() {
    sub.textContent = s.nameOf(s.id) || 'Sheets'
    title.textContent = pages[at]?.name ?? words
    line(pages[at]?.name ?? '')
    for (const k of [at, at + 1, at - 1]) void fill(k)
  }
  async function fill(k) {
    const node = scroller.children[k], page = pages[k]
    if (!node || node.asked) return
    node.asked = true
    try { node.firstElementChild.src = await s.image(page.uri) }
    catch { node.asked = false; if (pages[at] === page) title.textContent = 'This page did not load' }
  }
  scroller.onscroll = () => { const k = clamp(Math.round(scroller.scrollLeft / scroller.clientWidth), 0, Math.max(0, pages.length - 1)); if (k !== at) { scroller.children[at]?.classList.remove('in'); at = k; draw() } }
  function use(next) {
    pages = next
    at = 0
    scroller.replaceChildren()
    for (const page of pages) {
      const node = el(`<button class="fn-page${page.drawing ? ' wide' : ''}" aria-label="Zoom ${esc(page.name)}"><img alt="${esc(page.name)}"></button>`, scroller)
      node.onclick = e => {
        const b = node.firstElementChild.getBoundingClientRect(), x = (e.clientX - b.left) / b.width, y = (e.clientY - b.top) / b.height
        if (!node.classList.toggle('in')) return
        node.scrollTo(node.scrollWidth * x - node.clientWidth / 2, node.scrollHeight * y - node.clientHeight / 2)
      }
    }
    scroller.scrollLeft = 0
    draw()
  }
  s.on(update)
  function update() {
    const id = s.id, now = `${id} ${s.version} ${s.model(id)?.current_successful_source_revision}`
    if (!s.ready) return draw()
    if (now !== was) {
      const mine = ++turn
      was = now
      words = id ? 'Loading' : 'No sheets yet'
      use([])
      if (id) s.latest(id).then(o => { if (mine === turn) { words = 'No sheets for this one'; use(o.pages) } })
        .catch(() => { if (mine === turn) { was = null; words = 'Could not open this one'; draw() } })
    }
    draw()
  }
  update()
}

const G = '#797d85'
export default [
  { name: 'Parts', solid: true, run: parts, icon: `<path d="M512 170 800 300 512 430 224 300Z" fill="${YOU}"/><path d="M512 400 800 530 512 660 224 530Z" fill="${SYS}" stroke="#000" stroke-width="36" paint-order="stroke"/><path d="M512 630 800 760 512 890 224 760Z" fill="${G}" stroke="#000" stroke-width="36" paint-order="stroke"/>` },
  { name: 'Bench', solid: true, run: bench, icon: `<path d="M512 188 792 350 512 512 232 350Z" fill="${YOU}"/><path d="M216 404 484 560V844L216 688Z" fill="${SYS}"/>${[[600, 620], [700, 562], [800, 504], [600, 730], [700, 672], [800, 614]].map(([x, y]) => `<circle cx="${x}" cy="${y}" r="34" fill="${G}"/>`).join('')}` },
  { name: 'Section', solid: true, run: section, icon: `<path d="M216 260h270v504H216a40 40 0 0 1-40-40V300a40 40 0 0 1 40-40Z" fill="${YOU}"/><rect x="262" y="400" width="224" height="224" fill="#000"/><rect x="330" y="466" width="156" height="92" fill="${SYS}"/><rect x="512" y="180" width="44" height="664" rx="22" fill="${BAD}"/>${[640, 740, 840].flatMap(x => [312, 412, 512, 612, 712].map(y => `<circle cx="${x}" cy="${y}" r="26" fill="${G}"/>`)).join('')}` },
  { name: 'Sheets', run: sheets, icon: `<path d="M300 184h330l158 158v498H300a44 44 0 0 1-44-44V228a44 44 0 0 1 44-44Z" fill="${YOU}"/><path d="M630 184 788 342H630Z" fill="${G}"/><path d="M522 420 664 502 522 584 380 502Z" fill="${SYS}" stroke="#000" stroke-width="20"/><rect x="380" y="668" width="284" height="44" rx="22" fill="#000"/>` },
]
