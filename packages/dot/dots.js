import './dot'
import './dots.css'

const YOU = '#faf5eb', SYS = '#b3c7e6', BAD = '#ff7a69', DIM = '#9599a2'
const calm = matchMedia('(prefers-reduced-motion: reduce)').matches
const clamp = (v, a = 0, b = 1) => Math.min(b, Math.max(a, v))
const ease = t => 1 - (1 - t) ** 3
const el = (html, parent) => {
  const t = document.createElement('template')
  t.innerHTML = html.trim()
  const node = t.content.firstElementChild
  parent?.append(node)
  return node
}

/* Dots */
const canvases = new Map()
const seen = new IntersectionObserver(list => list.forEach(e => { const v = canvases.get(e.target); if (v) v.on = e.isIntersecting }))
function dots(parent, draw, cls = '') {
  const c = document.createElement('canvas')
  c.className = cls
  c.setAttribute('aria-hidden', 'true')
  parent.append(c)
  canvases.set(c, { draw, on: true, g: c.getContext('2d') })
  seen.observe(c)
  return c
}
// Full rate while someone interacts, half rate for ambient motion.
let touched = 0, drawn = 0
for (const type of ['pointerdown', 'pointermove', 'keydown', 'wheel']) addEventListener(type, () => { touched = performance.now() }, { passive: true, capture: true })
requestAnimationFrame(function frame(now) {
  if (now - touched > 2500 && now - drawn < 30) return void requestAnimationFrame(frame)
  drawn = now
  for (const [c, v] of canvases) {
    if (!c.isConnected) { if (v.live) { canvases.delete(c); seen.unobserve(c) } continue }
    v.live = true
    if (!v.on) continue
    const w = c.clientWidth, h = c.clientHeight, r = Math.min(3, devicePixelRatio || 1)
    if (!w || !h) continue
    if (c.width !== Math.round(w * r) || c.height !== Math.round(h * r)) { c.width = Math.round(w * r); c.height = Math.round(h * r) }
    v.g.setTransform(r, 0, 0, r, 0, 0)
    v.g.clearRect(0, 0, w, h)
    v.draw(v.g, w, h, now)
  }
  requestAnimationFrame(frame)
})
function dot(g, x, y, r, color, a = 1) {
  if (a <= 0.01) return
  g.globalAlpha = Math.min(1, a)
  g.fillStyle = color
  g.beginPath()
  g.arc(x, y, r, 0, 7)
  g.fill()
}
const GLYPH = {
  0: '0e11111111110e', 1: '040c040404040e', 2: '0e11010204081f', 3: '1f02040201110e', 4: '02060a121f0202',
  5: '1f101e0101110e', 6: '0608101e11110e', 7: '1f010204080808', 8: '0e11110e11110e', 9: '0e11110f01020c', '-': '0000001f000000',
}
const digitsWidth = (text, p) => [...text].reduce((n, c) => n + (c === ':' ? 3 : 6), -1) * p
function digits(g, text, x, y, p, color, off = .09, a = 1) {
  for (const ch of text) {
    const cols = ch === ':' ? 2 : 5
    for (let r = 0; r < 7; r++) for (let c = 0; c < cols; c++) {
      const lit = ch === ':' ? c === 0 && (r === 2 || r === 4) : parseInt(GLYPH[ch].slice(r * 2, r * 2 + 2), 16) >> (4 - c) & 1
      if (ch === ':' && !lit) continue
      dot(g, x + c * p + p / 2 + (ch === ':' ? p / 2 : 0), y + r * p + p / 2, p * (lit ? .39 : .2), lit ? color : DIM, a * (lit ? 1 : off * 2))
    }
    x += (cols + 1) * p
  }
}
function level(g, w, h, p, share, color, off = .28) {
  const cols = Math.floor(w / p), rows = Math.floor(h / p), top = (h - rows * p) / 2
  for (let c = 0; c < cols; c++) {
    const a = clamp(share * cols - c)
    for (let r = 0; r < rows; r++) {
      const y = top + r * p + p / 2, x = c * p + p / 2
      if (a < 1) dot(g, x, y, p * .2, DIM, off)
      if (a) dot(g, x, y, p * .34, color, a)
    }
  }
}

/* Words come apart into their own dots. */
function dissolve(app, node, { color = YOU, dx = 26, dy = -10 } = {}) {
  if (calm || !node?.isConnected) return
  const a = app.getBoundingClientRect(), b = node.getBoundingClientRect(), css = getComputedStyle(node)
  const w = Math.ceil(b.width), h = Math.ceil(b.height)
  if (!w || !h) return
  const c = new OffscreenCanvas(w, h), g = c.getContext('2d', { willReadFrequently: true })
  g.font = `${css.fontWeight} ${css.fontSize} ${css.fontFamily}`
  if (css.letterSpacing !== 'normal') g.letterSpacing = css.letterSpacing
  g.textBaseline = 'middle'
  const size = parseFloat(css.lineHeight) || parseFloat(css.fontSize) * 1.4
  const lines = []
  for (const word of (node.value ?? node.textContent).split(' ')) {
    const last = lines.at(-1)
    if (last && g.measureText(`${last} ${word}`).width <= w + 1) lines[lines.length - 1] += ' ' + word
    else lines.push(word)
  }
  const top = (h - lines.length * size) / 2
  g.textAlign = css.textAlign === 'center' ? 'center' : 'left'
  lines.forEach((line, i) => g.fillText(line, g.textAlign === 'center' ? w / 2 : 0, top + (i + .5) * size))
  const px = g.getImageData(0, 0, w, h).data, p = size > 34 ? 3 : 2.25, bits = []
  for (let y = 0; y < h; y += p) for (let x = 0; x < w; x += p)
    if (px[(Math.floor(y) * w + Math.floor(x)) * 4 + 3] > 90) bits.push([x, y, Math.random(), Math.random() - .5])
  const x0 = b.left - a.left - app.clientLeft, y0 = b.top - a.top - app.clientTop
  let start
  const fx = dots(app, (g, W, HH, now) => {
    start ??= now
    const t = (now - start) / 900
    if (t > 1.5) return fx.remove()
    for (const [x, y, r, s] of bits) {
      const k = clamp((t - x / w * .45) / (.55 + r * .4)), e = k * k
      dot(g, x0 + x + e * dx * (1 + r * 2), y0 + y + e * (dy * (1 + r * 3) + s * 40), p * (.4 + .15 * Math.sin(k * 3)), color, 1 - k)
    }
  }, 'fx')
}

/* Rows keep their identity and glide when the order changes. */
function keyed(parent, make, update) {
  const rows = new Map()
  return items => {
    const from = new Map([...rows].map(([id, n]) => [id, n.offsetTop]))
    const keep = new Set(items.map(t => t.id))
    for (const [id, n] of rows) if (!keep.has(id)) { n.remove(); rows.delete(id) }
    items.forEach((t, i) => {
      let n = rows.get(t.id)
      if (!n) { n = make(t); rows.set(t.id, n) }
      if (parent.children[i] !== n) parent.insertBefore(n, parent.children[i] ?? null)
      update(n, t)
    })
    if (!calm) for (const [id, n] of rows) {
      const d = from.has(id) ? from.get(id) - n.offsetTop : 0
      if (d) n.animate([{ transform: `translateY(${d}px)` }, { transform: 'none' }], { duration: 320, easing: 'cubic-bezier(.2,.8,.2,1)' })
      else if (!from.has(id)) n.animate([{ opacity: 0 }, { opacity: 1 }], 240)
    }
    return rows
  }
}

const ring = Array.from({ length: 14 }, (_, i) => {
  const a = i / 14 * Math.PI * 2
  return `<circle cx="${(14 + 9.5 * Math.cos(a)).toFixed(2)}" cy="${(14 + 9.5 * Math.sin(a)).toFixed(2)}" r="1.25"/>`
}).join('')
const mark = title => `<button class="mark" aria-label="Finish ${title}"><svg viewBox="0 0 28 28">${ring}<circle class="core" cx="14" cy="14" r="5.5"/></svg></button>`
const grip = '<svg class="grip" viewBox="0 0 12 18"><circle cx="3" cy="3" r="1.5"/><circle cx="9" cy="3" r="1.5"/><circle cx="3" cy="9" r="1.5"/><circle cx="9" cy="9" r="1.5"/><circle cx="3" cy="15" r="1.5"/><circle cx="9" cy="15" r="1.5"/></svg>'
const esc = s => s.replace(/[&<>"]/g, c => `&#${c.charCodeAt()};`)

function toaster(app) {
  let node, timer
  return (text, undo) => {
    node?.remove()
    clearTimeout(timer)
    node = el(`<div class="toast" role="status"><span>${esc(text)}</span>${undo ? '<button>Undo</button>' : ''}</div>`, app)
    const mine = node
    if (undo) node.lastElementChild.onclick = () => { undo(); mine.remove() }
    timer = setTimeout(() => mine.remove(), undo ? 5000 : 3500)
  }
}

/* Switches between the ways an app can look. Each view is { name, icon }, with solid shapes on a 1024 grid. */
function viewBar(parent, views, pick) {
  const bar = el('<nav class="viewbar" aria-label="Views"><div></div><p role="status"></p></nav>', parent)
  const [tabs, status] = bar.children
  const buttons = views.map(({ name, icon }, i) => {
    const b = el(`<button aria-label="${esc(name)}" title="${esc(name)}"><svg viewBox="172 172 680 680" aria-hidden="true">${icon}</svg></button>`, tabs)
    b.onclick = () => pick(i)
    return b
  })
  addEventListener('keydown', e => {
    if (!e.target.closest?.('input,textarea,.sheet') && !e.metaKey && !e.ctrlKey && !e.altKey && views[e.key - 1]) pick(e.key - 1)
  })
  return {
    node: bar,
    select: i => buttons.forEach((b, k) => b.setAttribute('aria-pressed', k === i)),
    status: text => { if (status.textContent !== text) status.textContent = text },
    action(label, icon, act) {
      const b = el(`<button aria-label="${esc(label)}" title="${esc(label)}"><svg viewBox="0 0 24 24" class="stroke" aria-hidden="true"><path d="${icon}"/></svg></button>`, bar)
      b.onclick = act
      return b
    },
  }
}

/* Runs one view at a time over a store with on(listener), and opens the one this browser used last. */
function stage(root, store, views, { recall, remember }) {
  let app, current, off = []
  const bar = viewBar(root, views, i => { remember('view', views[i].name); show(i) })
  store.status = bar.status
  function show(i) {
    current = i
    app?.remove()
    off.forEach(f => f())
    off = []
    app = el('<div class="app" data-feedback-private=""></div>', root)
    store.toast = toaster(app)
    // A view listens only while it is on screen.
    views[i].run(app, Object.create(store, { on: { value: f => off.push(store.on(f)) }, toast: { get: () => store.toast } }))
    bar.select(i)
  }
  // Storage can be slow or blocked, so do not wait long for it.
  Promise.race([recall('view'), new Promise(done => setTimeout(done, 800))]).catch(() => {}).then(name => {
    if (current === undefined) show(Math.max(0, views.findIndex(v => v.name === name)))
  })
  return { bar, show, redraw: () => { if (current !== undefined) show(current) } }
}

/* A panel over the whole app. Escape or Close removes it and runs the closed callbacks. */
function sheet(root, store, title) {
  const node = el(`<section class="sheet" role="dialog" aria-label="${esc(title)}"><header><h2>${esc(title)}</h2><button aria-label="Close"><svg viewBox="0 0 24 24"><path d="M5 5l14 14M5 19L19 5"/></svg></button></header><div class="sheet-body" data-feedback-private=""></div><footer></footer></section>`, root)
  const [head, body, foot] = node.children
  const before = store.toast, back = document.activeElement, closed = []
  const close = () => {
    removeEventListener('keydown', key, true)
    store.toast = before
    node.remove()
    closed.forEach(f => f())
    back?.focus?.()
  }
  const key = e => {
    if (e.key === 'Escape') close()
    else if (!node.contains(e.target)) e.stopPropagation()
  }
  addEventListener('keydown', key, true)
  head.lastElementChild.onclick = close
  head.lastElementChild.focus()
  store.toast = toaster(node)
  return { node, body, foot, close, closed: f => closed.push(f) }
}

/* One pointer gesture: start, move and end with the distance so far. */
function drag(node, { start, move, end, tap, slop = 5 }) {
  node.addEventListener('pointerdown', e => {
    if (e.button || e.target.closest('input,button') && e.target.closest('input,button') !== node) return
    const x = e.clientX, y = e.clientY
    let on = false
    const info = v => ({ dx: v.clientX - x, dy: v.clientY - y, x: v.clientX, y: v.clientY, e: v })
    const moved = v => {
      if (v.pointerId !== e.pointerId) return
      const i = info(v)
      if (!on) {
        if (Math.hypot(i.dx, i.dy) < slop) return
        if (start?.(i) === false) return stop()
        on = true
        try { node.setPointerCapture(e.pointerId) } catch {}
      }
      move?.(i)
    }
    const up = v => {
      if (v.pointerId !== e.pointerId) return
      stop()
      if (on) end?.(info(v), v.type === 'pointercancel')
      else if (v.type === 'pointerup') tap?.(info(v))
    }
    const stop = () => { removeEventListener('pointermove', moved); removeEventListener('pointerup', up); removeEventListener('pointercancel', up) }
    addEventListener('pointermove', moved)
    addEventListener('pointerup', up)
    addEventListener('pointercancel', up)
  })
}
const every = (node, f) => { const t = setInterval(() => node.isConnected ? f() : clearInterval(t), 1000) }

export {
  YOU, SYS, BAD, DIM, calm, clamp, ease, el, esc, dots, dot, digits, digitsWidth, level, dissolve, keyed,
  mark, grip, toaster, viewBar, stage, sheet, drag, every,
}
