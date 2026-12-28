import { YOU, SYS, DIM, calm, clamp, el, esc, dots, dot, digits, digitsWidth, keyed, drag } from 'shell:dots'
import { title } from './smarthome.js'

const INKISH = '#f1f3f7'
const mean = list => { const on = list.filter(l => l.level); return on.length ? on.reduce((n, l) => n + l.level, 0) / on.length : 0 }
const percent = list => { const v = Math.round(mean(list)); return v ? `${v}%` : list.some(l => l.known) ? list.every(l => l.gone) ? 'Offline' : 'Off' : '' }

const lit = h => {
  const n = h.lights.filter(l => l.level && l.id !== 'x1c').length
  return !h.ready ? 'Home' : n ? `${n} ${n > 1 ? 'lights' : 'light'} on` : 'All dark'
}

/* Slide sets every lit lamp in the list, or all of them when it is dark. */
function dimmer(node, h, list, { tap, slide }) {
  let from, chosen, wide
  drag(node, {
    tap,
    start: i => {
      if (!list.length || Math.abs(i.dy) > Math.abs(i.dx)) return false
      from = mean(list); chosen = list.filter(l => l.level); if (!chosen.length) chosen = list.filter(l => !l.gone)
      wide = Math.max(130, node.clientWidth * .85); slide?.(true)
    },
    move: i => { for (const l of chosen) h.level(l, from + i.dx / wide * 100); h.emit() },
    end: () => { slide?.(false); h.emit() },
  })
  node.addEventListener('keydown', e => {
    const d = { ArrowRight: 10, ArrowLeft: -10 }[e.key]
    if (d) { const on = list.filter(l => l.level); for (const l of on.length ? on : list) h.level(l, mean(list) + d); h.emit() }
    if (e.key === ' ' || e.key === 'Enter') { e.preventDefault(); tap() }
  })
}

/* Shared: heat, locks, scenes */
const target = (h, z) => !h.ready ? '' : z.off ? 'Off' : `To ${z.to}°`
function slider(n, z) {
  n.setAttribute('aria-valuemin', z.lo); n.setAttribute('aria-valuemax', z.hi); n.setAttribute('aria-valuenow', z.to)
}
const LOCK = { locking: 'Locking', unlocking: 'Unlocking', jammed: 'Jammed', unavailable: 'Offline', unknown: 'Unknown', '': '' }
const lockText = (d, hint) => hint ? 'Hold to unlock' : LOCK[d.state] ?? (d.shut ? 'Locked' : 'Unlocked')
const lockLabel = d => `${d.name}, ${lockText(d)}${d.can ? d.shut ? '. Hold to unlock' : '. Press to lock' : ''}`
function heat(parent, h, z) {
  const n = el(`<div class="heat" role="slider" tabindex="0" aria-label="${z.name} heat"><p><span>${z.name} <b></b></span><output></output></p></div>`, parent), out = n.querySelector('output')
  let held = false
  dots(n, (g, w, H) => {
    const p = 6, cols = Math.floor(w / p), range = z.hi - z.lo, at = z.off || !h.ready ? -1 : (z.to - z.lo) / range * (cols - 1), now = z.now === null ? -9 : clamp((z.now - z.lo) / range) * (cols - 1)
    for (let c = 0; c < cols; c++) for (let r = 0; r < 4; r++) {
      const here = Math.abs(c - at) < .8, room = Math.abs(c - now) < .5, x = c * p + 3, y = H / 2 + (r - 1.5) * p
      dot(g, x, y, here ? 2.6 : c < at ? 1.9 : 1, here ? YOU : c < at ? SYS : DIM, here ? 1 : c < at ? held ? .9 : .5 : .4)
      if (room && r === 3) dot(g, x, y + 8, 2, SYS)
    }
  })
  const set = v => h.heat(z, v)
  let from
  drag(n, { start: i => { if (!z.can || Math.abs(i.dy) > Math.abs(i.dx)) return false; from = z.to; held = true }, move: i => set(from + i.dx / n.clientWidth * (z.hi - z.lo)), end: () => { held = false; h.emit() },
    tap: i => { const b = n.getBoundingClientRect(); set(z.lo + (i.x - b.left - 14) / (b.width - 28) * (z.hi - z.lo)) } })
  n.onkeydown = e => { const d = { ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1 }[e.key]; if (d) { e.preventDefault(); set(z.to + d * z.step) } }
  const show = () => {
    out.textContent = target(h, z)
    n.querySelector('b').textContent = z.now === null ? '' : `${Math.round(z.now)}°`
    slider(n, z)
  }
  h.on(show); show()
}
function lock(parent, h, d, cls = 'lock') {
  const n = el(`<button class="${cls}"><span>${d.name}</span><output></output></button>`, parent), out = n.querySelector('output')
  let since = 0, hint = 0, opened = 0
  n.prepend(dots(n, (g, w, H, now) => {
    const f = since ? clamp((now - since) / 850) : 0
    if (since && f === 1) { since = 0; clearTimeout(hint); hint = 0; opened = now; h.lock(d, false) }
    const p = 6, cols = Math.floor(w / p), rows = Math.floor(H / p), after = clamp(1 - (now - opened) / 500)
    if (f || opened && after) for (let c = 0; c < cols; c++) for (let r = 0; r < rows; r++) {
      const on = f ? clamp(f * cols - c) : after
      dot(g, c * p + 4, r * p + 4, 2.4 * on, YOU, f ? .9 : after)
    }
    n.classList.toggle('busy', !!f)
  }))
  const show = () => {
    n.classList.toggle('open', d.state === 'unlocked')
    out.textContent = lockText(d, hint)
    n.setAttribute('aria-label', lockLabel(d))
  }
  const down = () => { if (d.shut && d.can) since = performance.now() }
  const up = () => {
    if (!d.can) h.lock(d, true)
    else if (since) { since = 0; clearTimeout(hint); hint = setTimeout(() => { hint = 0; show() }, 1500); show() }
    else if (!d.shut && performance.now() - opened > 400) h.lock(d, true)
  }
  n.onpointerdown = e => { if (!e.button) down() }
  n.onpointerup = up
  n.onpointerleave = n.onpointercancel = () => { since = 0 }
  n.onkeydown = e => { if ((e.key === ' ' || e.key === 'Enter') && !e.repeat) down() }
  n.onkeyup = e => { if (e.key === ' ' || e.key === 'Enter') up() }
  n.oncontextmenu = e => e.preventDefault()
  h.on(show); show()
}
function scenes(parent, h) {
  const bar = el('<div class="scenes" role="group" aria-label="Scenes"></div>', parent)
  const draw = keyed(bar, s => {
    const n = el(`<button><span>${esc(s.name)}</span></button>`)
    n.prepend(dots(n, (g, w, H) => {
      const list = h.lights.filter(l => l.id !== 'x1c' && !l.gone), p = 5, rows = Math.floor(H / p), x0 = (w - (list.length - 1) * p) / 2
      list.forEach((l, c) => { for (let r = 0; r < rows; r++) { const v = s.set?.[l.id], on = v && r < Math.max(1, Math.round(v / 100 * rows)); dot(g, x0 + c * p, H - r * p - 3, on ? 2 : .9, on ? l.color : DIM, on ? 1 : .3) } })
    }))
    n.onclick = () => h.play(s)
    return n
  }, (n, s) => n.setAttribute('aria-pressed', h.scene === s))
  const show = () => { bar.hidden = !h.scenes.length; draw(h.scenes) }
  h.on(show); show()
}
function homeTop(app, h) {
  const top = el('<header class="top"><p><span></span><br><span></span></p></header>', app), [sky, doors] = top.querySelectorAll('span')
  top.prepend(dots(top, (g, w, H) => digits(g, short(Date.now()), 0, 0, Math.min(6, H / 7), YOU, 0), 'top-clock'))
  const show = () => {
    const open = h.doors.filter(d => d.state === 'on')
    sky.textContent = SKY[h.weather] ?? title(h.weather)
    doors.textContent = open.length > 1 ? `${open.length} doors open` : open.length ? `${open[0].friendly_name.replace(/ sensor$/i, '')} open` : h.doors.length ? 'Doors closed' : ''
  }
  h.on(show); show()
}
const short = ms => { const d = new Date(ms); return `${d.getHours() % 12 || 12}:${String(d.getMinutes()).padStart(2, '0')}` }
const SKY = { 'clear-night': 'Clear', partlycloudy: 'Partly cloudy', 'snowy-rainy': 'Sleet', 'lightning-rainy': 'Thunderstorm', 'windy-variant': 'Windy', unavailable: '', unknown: '' }

/* House */
const ART = {
  bed: ['..##########..', '..#...##...#..', '.############.', '##############', '##############', '.#..........#.'],
  stand: ['.oo.', 'oooo', '.##.', '.##.', '####', '####', '#..#'],
  tree: ['...o...', '...#...', '..###..', '..#o#..', '.#####.', '.o###o.', '#######', '..o#o..', '...#...'],
  printer: ['#########', '#ooooooo#', '#.......#', '#...#...#', '#..###..#', '#.#####.#', '#########'],
  console: ['.ooo.', '.ooo.', '..#..', '#####', '#...#', '#...#', '#...#'],
  door: ['#####', '#...#', '#...#', '#...#', '#...#', '#..k#', '#...#', '#...#', '#...#', '#...#'],
  rack: ['#####', '#sss#', '#####', '#sss#', '#####', '#sss#', '#####', '#sss#', '#####'],
  stairs: ['......##', '......##', '....####', '....####', '..######', '..######', '########', '########'],
  pole: ['11...', '11#..', '..#22', '..#22', '33#..', '33#..', '..#..', '..#..', '..#..', '..#..', '..#..', '.###.'],
  tv: Array(6).fill('###############'),
  couch: ['.##############.', '################', '################', '################'],
  glow: ['oooooooooooooooo'],
  fire: ['#########', '#########', '##.....##', '##.....##', '##.....##', '##.....##'],
  fridge: ['#####', '#####', '#####', '.....', '#####', '#####', '#####', '#####', '#####', '#####'],
  upper: ['oooooo', '######', '######', '######'],
  counter: ['#############', '.#####.#####.', '.#####.#####.', '.#####.#####.'],
  car: ['....######....', '...#..#...#...', '#############.', '##############', '.##........##.'],
  plug: ['pp', 'pp', 'pp', '.#', '.#', '.#', '.#'],
  oak: ['..###..', '.#####.', '#######', '#######', '.#####.', '...#...', '...#...', '...#...'],
  post: ['oo', 'oo', '.#', '.#', '.#', '.#'],
}
const STRIPS = ['glow', 'upper', 'cafe']
/* art, x share, rows above the floor, lamps or lock */
const SET = {
  bed: [['cafe', 0, 0, 'ceil'], ['stand', 0, 0, 'doorn'], ['bed', .5, 0], ['stand', 1, 0, 'winn']],
  hall: [['tree', .5, 0, 'tree']],
  lab: [['printer', .5, 0, 'x1c']],
  entry: [['console', 0, 0, 'table'], ['door', .28, 0, 'front'], ['rack', .58, 0], ['stairs', 1, 0]],
  living: [['pole', 0, 0, 'f1', 'f2', 'f3'], ['tv', .4, 7], ['fire', 1, 0], ['couch', .42, 1], ['glow', .42, 0, 'couch']],
  kitchen: [['door', 0, 0, 'back'], ['fridge', .3, 0], ['counter', 1, 0], ['upper', .64, 8, 'kn'], ['upper', 1, 8, 'ks']],
  garage: [['plug', 0, 0], ['car', 1, 0]],
  yard: [['oak', 0, 0], ['post', 1, 0, 'out']],
}
const NEED = { bed: 24, hall: 9, lab: 11, entry: 26, living: 32, kitchen: 25, garage: 17, yard: 10 }
const power = w => w === null ? '' : w < 995 ? `${Math.round(w)} W` : `${(w / 1000).toFixed(1)} kW`
/* The string of bulbs around the bedroom ceiling. */
const cafe = cols => {
  const n = Math.min(20, Math.floor(cols / 2)), at = new Set(Array.from({ length: n }, (_, i) => Math.round((i + .5) * cols / n - .5)))
  return ['#'.repeat(cols), Array.from({ length: cols }, (_, i) => at.has(i) ? 'o' : '.').join('')]
}
function roomView(parent, h, r) {
  const n = el(`<div class="room r-${r.id}" role="button" tabindex="0"><p><span>${r.name}</span><output></output></p></div>`, parent), out = n.querySelector('output'), need = NEED[r.id]
  let P = 6
  let cells = [], bulbs = [], key = '', hot = false
  const place = (w, H) => {
    const cols = Math.floor(w / P), rows = Math.floor(H / P)
    cells = Array.from({ length: rows }, () => Array(cols).fill(0)); bulbs = []
    for (const [art, x, up, ...ids] of SET[r.id]) {
      const a = art === 'cafe' ? cafe(cols) : ART[art], lamps = ids.map(id => h.lights.find(l => l.id === id)), lock = h.locks.find(d => d.id === ids[0])
      const x0 = Math.round((cols - a[0].length) * x), y0 = art === 'cafe' ? 0 : rows - a.length - up, own = lamps.map(() => [])
      a.forEach((line, j) => [...line].forEach((ch, i) => {
        if (ch === '.' || !cells[y0 + j] || cells[y0 + j][x0 + i] === undefined) return
        const k = ch === 'o' ? 0 : '123'.indexOf(ch)
        cells[y0 + j][x0 + i] = k >= 0 ? lamps[k] ?? '#' : ch === 'k' ? lock ? { lock } : '#' : ch
        if (lamps[k]) own[k].push([x0 + i, y0 + j])
      }))
      lamps.forEach((lamp, k) => {
        const mine = own[k], n = art === 'cafe' ? 5 : STRIPS.includes(art) ? 3 : 1
        if (lamp && mine.length) for (let q = 0; q < n; q++) { const [i, j] = mine[Math.floor(mine.length * (q + .5) / n)]; bulbs.push({ lamp, i, j, k: 1 / Math.sqrt(n) }) }
      })
    }
  }
  dots(n, (g, w, H, now) => {
    h.tick(now)
    P = clamp(Math.floor(Math.min(H / 16, w / need)), 5, 10)
    const Z = P / 6, cols = Math.floor(w / P), rows = Math.floor(H / P)
    if (key !== `${cols},${rows},${P}`) { key = `${cols},${rows},${P}`; place(w, H) }
    const x0 = (w - (cols - 1) * P) / 2, y0 = H - rows * P + P / 2
    const many = new Set(bulbs.filter(b => b.lamp.shown >= .5).map(b => b.lamp.color)).size > 1
    for (let j = 0; j < rows; j++) for (let i = 0; i < cols; i++) {
      let lit = 0, best = 0, color = YOU, mix = null
      for (const b of bulbs) {
        if (b.lamp.shown < .5) continue
        const s = b.lamp.shown / 100, d = Math.hypot(i - b.i, j - b.j), v = s * b.k * Math.max(0, 1 - d / (11 + 11 * s)) ** 1.35 * 1.5
        lit += v
        if (v > best) { best = v; color = b.lamp.color }
        if (many && v > 0) { mix ??= [0, 0, 0, 0]; const q = v * v; for (let z = 0; z < 3; z++) mix[z] += q * parseInt(b.lamp.color.slice(1 + z * 2, 3 + z * 2), 16); mix[3] += q }
      }
      if (mix) color = `rgb(${mix.slice(0, 3).map(z => Math.round(z / mix[3])).join()})`
      lit = Math.min(1, lit)
      const c = cells[j][i], x = x0 + i * P, y = y0 + j * P
      if (c?.id) dot(g, x, y, 2.7 * Z, c.shown > .5 ? c.color : DIM, c.shown > .5 ? .45 + c.shown / 180 : c.gone ? .28 : .55)
      else if (c?.lock) dot(g, x, y, 2.7 * Z, c.lock.shut ? SYS : YOU, 1)
      else if (c === 'p') dot(g, x, y, 2.35 * Z, h.charger.on ? YOU : DIM, h.charger.on ? .9 : .36)
      else if (c === 's') dot(g, x, y, 1.9 * Z, SYS, Math.sin(now / 260 + i * 7.3 + j * 3.1) > -.2 ? .95 : .2)
      else if (c === '#') dot(g, x, y, 2.35 * Z, lit > .06 ? color : DIM, .36 + lit * .5)
      else { dot(g, x, y, (.75 + lit * 1.15) * Z, lit > .03 ? color : DIM, .16 + lit * .74) }
    }
    if (r.id === 'garage' && h.charger.charging && rows > 8) for (let k = 0; k < 3; k++) {
      const t = calm ? k / 3 : (now / 1400 + k / 3) % 1, a = 2, b = cols - 13, y = y0 + (rows - 7) * P
      dot(g, x0 + (a + (b - a + 3) * t) * P, y - Math.sin(t * Math.PI) * 14 * Z, 2.4 * Z, '#fff', Math.sin(t * Math.PI))
    }
  })
  const tap = i => {
    if (r.id === 'garage') return h.charge()
    const b = n.querySelector('canvas').getBoundingClientRect(), rows = cells.length, x0 = (b.width - (cells[0].length - 1) * P) / 2, y0 = b.height - rows * P + P / 2
    const near = i && bulbs.map(v => [v, Math.hypot(i.x - b.left - x0 - v.i * P, i.y - b.top - y0 - v.j * P)]).filter(v => v[1] < 22).sort((a, c) => a[1] - c[1])[0]
    h.toggle(near ? [near[0].lamp] : r.lights)
  }
  dimmer(n, h, r.lights, { tap, slide: v => { hot = v; n.classList.toggle('hot', v) } })
  const show = () => {
    out.textContent = r.id === 'garage' ? !h.ready || !h.charger.entity ? '' : h.charger.charging ? 'Charging' : h.charger.on ? 'On' : 'Off' : r.id === 'entry' && h.closet && !hot ? 'Closet open' : percent(r.lights)
    n.classList.toggle('lit', r.lights.some(l => l.level))
    n.setAttribute('aria-label', `${r.name}, ${out.textContent}`)
  }
  h.on(show); show()
}
function houseView(app, h) {
  homeTop(app, h)
  const stage = el('<div class="house"></div>', app)
  const stars = Array.from({ length: 70 }, (_, i) => [(i * .618) % 1, (i * .377 + .05) % 1, i % 7])
  dots(stage, (g, w, H, now) => {
    const d = new Date(), t = d.getHours() + d.getMinutes() / 60, day = clamp((t - 7) / 10, -1, 2), up = t > 7 && t < 17
    const bed = stage.querySelector('.r-bed'), off = stage.querySelector('.r-lab'), a = bed.offsetLeft, b = off.offsetLeft + off.offsetWidth, base = bed.offsetTop - 5, peak = Math.max(10, base - Math.min(74, (b - a) * .2)), mid = (a + b) / 2
    const wet = /rain|pour|snow|hail/.exec(h.weather)?.[0]
    if (!up && !wet) for (const [x, y, k] of stars) dot(g, x * w, y * H, k ? 1 : 1.7, INKISH, .35 + .3 * Math.sin(now / 900 + k * 2))
    const sx = 26 + (w - 52) * (up ? day : ((t + 24 - 17) % 24) / 14), sy = Math.max(22, base * .28) - Math.sin(clamp(up ? day : .5) * Math.PI) * 6
    if (!wet) for (let ring = 0; ring < 3; ring++) for (let i = 0, n = ring * 7 || 1; i < n; i++) dot(g, sx + Math.cos(i / n * 6.283) * ring * 6, sy + Math.sin(i / n * 6.283) * ring * 6, 2.5, up ? '#ffd58a' : SYS, 1)
    if (up && !wet) for (let i = 0; i < 12; i++) { const q = i / 12 * 6.283 + (calm ? 0 : now / 9000); dot(g, sx + Math.cos(q) * 21, sy + Math.sin(q) * 21, 1.5, '#ffd58a', .7) }
    if (wet) {
      const snow = wet === 'snow'
      for (const [x, y, k] of stars) dot(g, (x + (snow && !calm ? Math.sin(now / 1500 + k) * .01 : 0)) * w, calm ? y * H : (y * H + now / (snow ? 60 : 9)) % H, snow ? 1.8 : 1.2, snow ? INKISH : SYS, .6)
    }
    g.globalAlpha = 1; g.fillStyle = '#000'; g.beginPath(); g.moveTo(a, base + 6); g.lineTo(mid, peak - 4); g.lineTo(b, base + 6); g.fill()
    const steps = Math.round((b - a) / 7), festive = d.getMonth() === 11 || !d.getMonth() && d.getDate() < 7
    for (let i = 0; i <= steps; i++) {
      const f = i / steps, x = a + 3 + (b - a - 6) * f, y = base - (base - peak) * (1 - Math.abs(f - .5) * 2)
      dot(g, x, y, 2.3, DIM, .8)
      const bulb = i % 3 === 1 && Math.floor(now / 700 + i / 3) % 3
      if (festive && i % 3 === 1) dot(g, x, y + 8, 1.9, ['#ff7a69', '#ffd58a', '#8fd6a8'][(i - 1) / 3 % 3], bulb ? .95 : .35)
    }
  }, 'sky')
  for (const r of h.rooms) roomView(stage, h, r)
  const low = el('<div class="low"></div>', app)
  const hs = el('<div class="pair"></div>', low), ls = el('<div class="pair"></div>', low)
  h.zones.forEach(z => heat(hs, h, z)); h.locks.forEach(d => lock(ls, h, d))
  scenes(app, h)
}

/* Pads: the size of the dots is the brightness of the light */
function padsView(app, h) {
  let view = null
  const top = el('<header class="hp-top"><h1></h1><button class="plain">All rooms</button></header>', app), grid = el('<div class="hp-grid"></div>', app), [heading, back] = top.children
  const face = (name, draw, role = 'button') => {
    const n = el(`<div class="hp" role="${role}" tabindex="0"><div class="hp-face"></div><p><span>${esc(name)}</span><output></output></p></div>`, grid)
    dots(n.firstElementChild, draw)
    return [n, n.querySelector('output')]
  }
  const field = (g, w, H, f, p = 10) => { const cols = Math.floor(w / p), rows = Math.floor(H / p), x0 = (w - (cols - 1) * p) / 2, y0 = (H - (rows - 1) * p) / 2; for (let j = 0; j < rows; j++) for (let i = 0; i < cols; i++) f(x0 + i * p, y0 + j * p, i, j, cols, rows) }
  let updates = [], gone
  const signature = () => h.lights.filter(l => l.gone).map(l => l.id).join()
  const lightPad = (name, list, room) => {
    const [n, out] = face(name, (g, w, H, now) => {
      h.tick(now)
      field(g, w, H, (x, y, i, j, cols, rows) => {
        const spot = i / cols * list.length, l = list[Math.min(list.length - 1, Math.floor(spot))], v = l.shown / 100
        const u = (spot % 1 - .5) * 2, far = Math.hypot(u, (j + .5) / rows * 2 - 1) / 1.42
        const r = clamp(v * 1.75 - far * .75 * (1.15 - v)) * 4.7
        dot(g, x, y, Math.max(1, r), r > 1 ? l.color : DIM, r > 1 ? 1 : .3)
      })
    })
    let timer
    n.addEventListener('pointerdown', () => { if (room && list.length > 1) timer = setTimeout(() => { n.dataset.split = 1; view = room; build() }, 480) })
    for (const e of ['pointermove', 'pointerup', 'pointercancel']) n.addEventListener(e, v => { if (e !== 'pointermove' || Math.hypot(v.movementX, v.movementY) > 2) clearTimeout(timer) })
    n.oncontextmenu = e => e.preventDefault()
    dimmer(n, h, list, { tap: () => { if (!n.dataset.split) h.toggle(list) }, slide: () => clearTimeout(timer) })
    updates.push(() => { out.textContent = percent(list); n.classList.toggle('lit', list.some(l => l.level)); n.setAttribute('aria-pressed', list.some(l => l.level)) })
  }
  const heatPad = z => {
    let held = false, from
    const [n, out] = face(z.name, (g, w, H) => {
      const p = Math.min(12, Math.floor(w / 13)), t = String(Math.round(held || z.now === null ? z.to : z.now)), share = z.off ? 0 : (z.to - z.lo) / (z.hi - z.lo)
      if (h.ready) digits(g, t, (w - digitsWidth(t, p)) / 2, (H - 7 * p) / 2 - 5, p, held ? YOU : SYS, .09)
      const c = Math.floor((w - 16) / 6)
      for (let i = 0; i < c; i++) dot(g, 11 + i * 6, H - 7, i / c < share ? 2.1 : 1, i / c < share ? held ? YOU : SYS : DIM, i / c < share ? .9 : .4)
    }, 'slider')
    const set = v => h.heat(z, v)
    drag(n, { start: i => { if (!z.can || Math.abs(i.dy) > Math.abs(i.dx)) return false; from = z.to; held = true }, move: i => set(from + i.dx / 12 * z.step), end: () => { held = false; h.emit() } })
    n.onkeydown = e => { const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key]; if (d) set(z.to + d * z.step) }
    updates.push(() => { out.textContent = target(h, z); slider(n, z) })
  }
  const lockPad = d => {
    let since = 0, open = 0, last = 0, tip = 0
    const shape = ['..###..', '.#...#.', '.#...#.', '#######', '#######', '###.###', '###.###', '#######']
    const [n, out] = face(d.name, (g, w, H, now) => {
      if (since && now - since > 850) { since = 0; clearTimeout(tip); tip = 0; n.dataset.just = 1; h.lock(d, false) }
      open += ((d.state === 'unlocked' ? 1 : 0) - open) * .2
      const f = since ? clamp((now - since) / 850) : 0, p = Math.min(12, Math.floor(H / 10), Math.floor(w / 9)), x0 = (w - 6 * p) / 2, y0 = (H - 7 * p) / 2 + 3
      shape.forEach((row, j) => [...row].forEach((ch, i) => { if (ch === '#') dot(g, x0 + i * p + (j < 3 ? open * p * 2.5 : 0), y0 + j * p - (j < 3 ? open * p * .8 : 0), p * .4, d.shut ? SYS : YOU, 1) }))
      if (f) for (let i = 0; i < 44; i++) { const a = i / 44 * 6.283 - 1.57; dot(g, w / 2 + Math.cos(a) * Math.min(w, H) * .47, H / 2 + Math.sin(a) * Math.min(w, H) * .47, i / 44 < f ? 2.6 : 1, YOU, i / 44 < f ? 1 : .3) }
    })
    const down = () => { if (d.shut && d.can) since = performance.now() }
    const up = () => {
      if (!d.can) h.lock(d, true)
      else if (since) { since = 0; clearTimeout(tip); tip = setTimeout(() => { tip = 0; h.emit() }, 1500); h.emit() }
      else if (!d.shut && !n.dataset.just) h.lock(d, true)
      delete n.dataset.just
    }
    n.onpointerdown = e => { if (!e.button) down() }; n.onpointerup = up; n.onpointercancel = n.onpointerleave = () => { since = 0 }
    n.oncontextmenu = e => e.preventDefault()
    n.onkeydown = e => { if ((e.key === ' ' || e.key === 'Enter') && !e.repeat) { e.preventDefault(); down() } }
    n.onkeyup = e => { if (e.key === ' ' || e.key === 'Enter') up() }
    updates.push(() => { out.textContent = lockText(d, tip); n.classList.toggle('lit', d.state === 'unlocked'); n.setAttribute('aria-label', lockLabel(d)) })
  }
  const press = (n, f) => { n.onclick = f; n.onkeydown = e => { if (e.key === ' ' || e.key === 'Enter') { e.preventDefault(); f() } } }
  const carPad = () => {
    const [n, out] = face('Car charger', (g, w, H, now) => {
      const a = ART.car, p = Math.min(11, Math.floor(w / 15)), x0 = (w - 13 * p) / 2, y0 = H / 2
      a.forEach((row, j) => [...row].forEach((ch, i) => { if (ch === '#') dot(g, x0 + i * p, y0 + j * p - p, p * .4, DIM, .8) }))
      const m = Math.floor((w - 20) / 9)
      for (let i = 0; i < m; i++) { const step = (Math.floor(now / 90) - i) % 9, hot = h.charger.charging && step < 3 && step >= 0; dot(g, 14 + i * 9, H * .22, hot ? 3 : h.charger.on ? 1.8 : 1.2, h.charger.on ? YOU : DIM, hot ? 1 : h.charger.on ? .6 : .4) }
    })
    press(n, () => { h.charge() })
    updates.push(() => { const c = h.charger; out.textContent = !h.ready ? '' : c.charging ? `Charging ${power(c.watts)}` : !c.on ? 'Off' : c.watts === null ? 'On' : 'On, not charging'; n.classList.toggle('lit', c.charging); n.setAttribute('aria-pressed', h.charger.on) })
  }
  const doorsPad = () => {
    const [n, out] = face('Doors', (g, w, H) => {
      const list = h.doors, p = Math.min(9, Math.floor((w - 8) / Math.max(1, list.length * 4 - 1))), rows = Math.min(8, Math.floor(H / p)), x0 = (w - (list.length * 4 - 2) * p) / 2, y0 = (H - (rows - 1) * p) / 2
      list.forEach((d, k) => {
        const open = d.state === 'on'
        for (let j = 0; j < rows; j++) for (let i = 0; i < 3; i++) if (!open || !i || !j) dot(g, x0 + (k * 4 + i) * p, y0 + j * p, p * (open ? .4 : .3), open ? YOU : DIM, open ? 1 : .7)
      })
    })
    press(n, () => h.more('Doors'))
    updates.push(() => { const open = h.doors.filter(d => d.state === 'on').length; out.textContent = !h.ready ? '' : open ? `${open} open` : 'Closed'; n.classList.toggle('lit', open > 0) })
  }
  function build() {
    grid.replaceChildren(); updates = []; gone = signature()
    grid.dataset.room = view?.id ?? ''
    if (view) for (const l of view.lights) lightPad(l.name, [l])
    else {
      for (const id of ['living', 'kitchen', 'entry', 'bed', 'hall', 'yard', 'lab']) { const r = h.rooms.find(r => r.id === id); const list = r.lights.filter(l => !l.gone); if (list.length) lightPad(id === 'lab' ? 'Printer' : r.brief ?? r.name, list, r) }
      h.zones.forEach(heatPad); if (h.charger.entity) carPad(); h.locks.forEach(lockPad); doorsPad()
    }
    if (!calm) [...grid.children].forEach((n, i) => n.animate([{ opacity: 0, transform: 'scale(.86)' }, { opacity: 1, transform: 'none' }], { duration: 220, delay: i * 18, fill: 'backwards', easing: 'cubic-bezier(.2,.8,.2,1)' }))
    show()
  }
  back.onclick = () => { view = null; build() }
  app.addEventListener('keydown', e => { if (e.key === 'Escape' && view) back.onclick() })
  function show() {
    if (gone !== signature()) return build()
    heading.textContent = view ? view.name : lit(h)
    back.hidden = !view
    updates.forEach(f => f())
  }
  scenes(app, h); h.on(show); build()
}

/* Mixer */
function mixerView(app, h) {
  let last = null, held = false
  const head = el('<header class="mx-top"><div><h1></h1><p></p></div></header>', app)
  dots(head, (g, w, H) => { const t = String(last ? last.level : Math.round(mean(h.lights.filter(l => l.id !== 'x1c')))), p = 7; digits(g, t, w - digitsWidth(t, p), (H - 7 * p) / 2, p, held ? YOU : SYS, .09) })
  const groups = ['bed', 'hall', 'entry', 'living', 'kitchen', 'yard', 'lab'].map(id => h.rooms.find(r => r.id === id)).filter(r => r.lights.length)
  const desk = el('<div class="mx-desk"></div>', app), names = el('<div class="mx-names"></div>', app)
  let geo = []
  const lay = w => {
    const gap = w > 700 ? 28 : 8, min = w > 700 ? 90 : 34, small = groups.filter(r => r.lights.length < 3).map(r => Math.max(min, r.lights.length * (w > 700 ? 62 : 25))), rest = w - gap * (groups.length - 1) - small.reduce((a, b) => a + b, 0), unit = rest / groups.filter(r => r.lights.length >= 3).reduce((a, r) => a + r.lights.length, 0)
    let x = 0; geo = []
    groups.forEach((r, k) => { const W = r.lights.length < 3 ? small.shift() : unit * r.lights.length; geo.push({ r, x, w: W, k }); r.lights.forEach((l, i) => { l.x = x + W * i / r.lights.length; l.w = W / r.lights.length }); x += W + gap })
  }
  const lamps = groups.flatMap(r => r.lights)
  const c = dots(desk, (g, w, H, now) => {
    h.tick(now); lay(w)
    const p = w > 700 ? 9 : 7, rows = Math.floor(H / p)
    for (const l of lamps) {
      const cols = Math.max(2, Math.floor((l.w - 3) / p)), x0 = l.x + (l.w - (cols - 1) * p) / 2, v = l.shown / 100 * rows, peak = Math.ceil(v) - 1, mine = held && last === l
      for (let r = 0; r < rows; r++) for (let i = 0; i < cols; i++) {
        const on = clamp(v - r), y = H - r * p - p / 2
        if (l.gone && (r + i) % 2) continue
        dot(g, x0 + i * p, y, on ? p * (.27 + .14 * on) : 1, on ? l.color : DIM, on ? r === peak ? 1 : mine ? .95 : .78 : l.gone ? .2 : .33)
      }
    }
  })
  const paint = (x, y, was) => {
    const b = c.getBoundingClientRect(), v = clamp(1 - (y - b.top - 6) / (b.height - 12)) * 100, X = x - b.left
    const hit = l => X >= l.x - 2 && X < l.x + l.w + 2
    if (was) { const lo = Math.min(was[0], x) - b.left, hi = Math.max(was[0], x) - b.left; for (const l of lamps) { const m = l.x + l.w / 2; if (m > lo && m < hi && !l.gone) h.level(l, clamp(1 - (was[1] + (y - was[1]) * (m + b.left - was[0]) / (x - was[0]) - b.top - 6) / (b.height - 12)) * 100) } }
    const l = lamps.find(hit)
    if (l) { last = l; h.level(l, v < 3 ? 0 : v) }
    h.emit()
  }
  desk.onpointerdown = e => {
    if (e.button) return
    e.preventDefault(); desk.setPointerCapture(e.pointerId); held = true
    let was = [e.clientX, e.clientY]; paint(...was)
    desk.onpointermove = v => { const next = [v.clientX, v.clientY]; paint(...next, was); was = next }
    desk.onpointerup = desk.onpointercancel = () => { desk.onpointermove = null; held = false; h.emit() }
  }
  const keys = lamps.map(l => {
    const n = el(`<i role="slider" tabindex="0" aria-label="${esc(l.name)}" aria-valuemin="0" aria-valuemax="100"></i>`, desk)
    n.onfocus = () => { if (n.matches(':focus-visible')) { last = l; h.emit() } }
    n.onkeydown = e => { const d = { ArrowUp: 5, ArrowDown: -5 }[e.key]; if (d) { e.preventDefault(); h.level(l, l.level + d); h.emit() } }
    return n
  })
  const tabs = groups.map(r => { const n = el(`<button>${r.brief ?? r.name}</button>`, names); n.onclick = () => { last = null; h.toggle(r.lights) }; return n })
  const place = () => { lay(desk.clientWidth); geo.forEach((v, i) => { tabs[i].style.left = `${v.x}px`; tabs[i].style.width = `${v.w}px` }); lamps.forEach((l, i) => { keys[i].style.left = `${l.x}px`; keys[i].style.width = `${l.w}px` }) }
  new ResizeObserver(place).observe(desk)
  const [heading, sub] = head.firstElementChild.children
  const show = () => {
    heading.textContent = last ? last.name : h.scene?.name ?? lit(h)
    sub.textContent = last?.gone ? 'Offline' : 'Drag across to draw the light'
    keys.forEach((k, i) => { k.setAttribute('aria-valuenow', lamps[i].level); k.setAttribute('aria-label', lamps[i].name) })
    tabs.forEach((t, i) => t.setAttribute('aria-pressed', groups[i].lights.some(l => l.level)))
  }
  scenes(app, h)
  app.lastElementChild.addEventListener('click', () => { last = null; h.emit() })
  const low = el('<div class="low"></div>', app), hs = el('<div class="pair"></div>', low), ls = el('<div class="pair"></div>', low)
  h.zones.forEach(z => heat(hs, h, z)); h.locks.forEach(d => lock(ls, h, d))
  h.on(show); show()
}

export default [
  { name: 'House', run: houseView, icon: '<path d="M512 216 208 470v322a40 40 0 0 0 40 40h528a40 40 0 0 0 40-40V470Z" fill="#faf5eb" stroke="#faf5eb" stroke-width="40" stroke-linejoin="round"/><circle cx="512" cy="600" r="104" fill="#000"/>' },
  { name: 'Pads', run: padsView, icon: '<circle cx="352" cy="352" r="140" fill="#faf5eb"/><circle cx="672" cy="352" r="100" fill="#faf5eb"/><circle cx="352" cy="672" r="68" fill="#b3c7e6"/><circle cx="672" cy="672" r="40" fill="#797d85"/>' },
  { name: 'Mixer', run: mixerView, icon: '<rect x="180" y="372" width="124" height="420" rx="62" fill="#faf5eb"/><rect x="360" y="492" width="124" height="300" rx="62" fill="#b3c7e6"/><rect x="540" y="252" width="124" height="540" rx="62" fill="#faf5eb"/><rect x="720" y="572" width="124" height="220" rx="62" fill="#b3c7e6"/>' },
]
