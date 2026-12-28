import {
  YOU, SYS, DIM, calm, clamp, ease, el, esc, dots, dot, digits, digitsWidth, level, dissolve, keyed, mark, grip, drag, every,
} from 'shell:dots'
import { MIN, H, STOPS, stopAt, levelOf, span, clock, short, left, countdown, daily, parse } from './time.js'

function adder(parent, s, after, hint = 'Add a task, or “stretch in 20m”') {
  const f = el(`<form class="adder"><input aria-label="Add a task" placeholder="${hint}" maxlength="240" autocomplete="off" enterkeyhint="done"><output></output></form>`, parent)
  const [input, out] = f.children
  input.oninput = () => { const { at, every } = parse(input.value); out.textContent = at ? every ? `${every}, ${clock(at)}` : left(at) : '' }
  f.onsubmit = e => {
    e.preventDefault()
    const t = s.add(input.value)
    input.value = out.textContent = ''
    if (t) after?.(t)
  }
  return f
}

/* Scope: The chosen row lights up and its dots are the timer. */
function scope(app, s) {
  let sel = s.focus ?? s.sorted()[0]?.id, scrub = null
  const top = el('<header class="sc-top"></header>', app)
  dots(top, (g, w, h) => digits(g, short(Date.now()), 0, 0, 6, YOU), 'sc-clock')
  const count = el('<p></p>', top)
  const body = el('<div class="sc-body"><ul></ul><aside><p></p></aside></div>', app)
  const [ul, side] = body.children
  const big = dots(side, (g, w, h) => {
    const t = s.get(sel), p = Math.min(16, Math.floor(w / 24)), text = scrub ? (scrub.m ? countdown(Date.now() + scrub.m * MIN) : '--:--') : t?.at ? countdown(t.at) : '--:--'
    digits(g, text, (w - digitsWidth(text, p)) / 2, (h - p * 7) / 2, p, scrub ? YOU : t?.at ? SYS : '#3a3c42')
  })
  side.prepend(big)
  const finish = (t, n) => {
    if (n.classList.contains('going')) return
    dissolve(app, n.querySelector('.name'))
    n.classList.add('going')
    setTimeout(() => {
      n.classList.remove('going')
      const list = s.sorted(), next = list[list.indexOf(t) + 1] ?? list[list.indexOf(t) - 1]
      if (sel === t.id) sel = next?.id
      s.set(t, { done: true }, 'Done')
    }, calm ? 0 : 520)
  }
  const draw = keyed(ul, t => {
    const n = el(`<li class="sc-row"><div class="sc-line">${mark(esc(t.title))}<span class="name"></span><output></output></div>
      <div class="sc-more"><div class="sc-track" role="slider" tabindex="0" aria-label="Reminder" aria-valuemin="0" aria-valuemax="480"></div><button class="plain" aria-label="Delete">Delete</button></div></li>`)
    const track = n.querySelector('.sc-track')
    dots(track, (g, w, h) => {
      const mine = scrub?.id === t.id
      level(g, w, h, 6, mine ? scrub.share : levelOf(t.at), mine ? YOU : SYS)
    })
    const at = i => {
      const r = track.getBoundingClientRect(), share = clamp((i.x - r.left) / r.width)
      scrub = { id: t.id, share, m: stopAt(share) }
      show()
    }
    const set = () => { const { m } = scrub; scrub = null; s.set(t, { at: m ? Date.now() + m * MIN : null }) }
    drag(track, { slop: 0, start: at, move: at, end: set, tap: i => { at(i); set() } })
    n.querySelector('.mark').onclick = () => finish(t, n)
    n.querySelector('.plain').onclick = () => { sel = s.sorted().find(x => x !== t)?.id; s.drop(t) }
    const rename = () => {
      const name = n.querySelector('.name'), input = el('<input class="name" aria-label="Task name" maxlength="200" enterkeyhint="done">')
      input.value = t.title
      const close = save => {
        input.onblur = null
        input.replaceWith(name)
        const title = input.value.trim()
        if (save && title && title !== t.title) s.set(t, { title })
        else show()
      }
      input.onblur = () => close(true)
      input.onkeydown = e => { if (e.key === 'Enter' || e.key === 'Escape') { e.stopPropagation(); close(e.key === 'Enter') } }
      name.replaceWith(input)
      input.focus()
    }
    n.onclick = e => {
      if (e.target.closest('button,input,.sc-track')) return
      if (sel === t.id && e.target.closest('.name')) return rename()
      sel = t.id
      show()
    }
    n.bump = d => {
      const i = Math.round(levelOf(t.at) * (STOPS.length - 1)), m = STOPS[clamp(i + d, 0, STOPS.length - 1)]
      s.set(t, { at: m ? Date.now() + m * MIN : null })
    }
    n.finish = () => finish(t, n)
    return n
  }, (n, t) => {
    n.classList.toggle('on', t.id === sel)
    const mine = scrub?.id === t.id, out = n.querySelector('output')
    if (n.querySelector('.name').tagName !== 'INPUT') n.querySelector('.name').textContent = t.title
    out.textContent = mine ? scrub.m ? span(scrub.m) : 'Off' : t.at ? left(t.at) + (t.every ? `, ${t.every}` : '') : t.id === sel ? 'No reminder' : ''
    out.classList.toggle('sys', !mine && !!t.at)
    n.querySelector('.sc-track').setAttribute('aria-valuetext', out.textContent)
  })
  let rows
  function show() {
    const list = s.sorted()
    if (s.ready && (s.get(sel)?.done ?? true)) sel = list[0]?.id
    rows = draw(list)
    count.textContent = list.length ? `${list.length} to do` : s.ready ? 'All done' : ''
    side.querySelector('p').textContent = s.get(sel)?.title ?? ''
  }
  app.tabIndex = -1
  app.addEventListener('keydown', e => {
    if (e.target.closest('input')) return
    const list = s.sorted(), i = list.findIndex(t => t.id === sel)
    const go = { ArrowDown: () => sel = list[Math.min(list.length - 1, i + 1)]?.id, ArrowUp: () => sel = list[Math.max(0, i - 1)]?.id,
      ArrowRight: () => rows.get(sel)?.bump(1), ArrowLeft: () => rows.get(sel)?.bump(-1), Enter: () => rows.get(sel)?.finish() }[e.key]
    if (!go || e.key === 'Enter' && e.target.closest('button')) return
    e.preventDefault()
    go()
    show()
  })
  adder(app, s, t => { sel = t.id; show() })
  s.on(show)
  every(app, () => scrub || show())
  show()
}

/* Dial: the next twelve hours are a ring. Drop a task on it. */
function dial(app, s) {
  let sel = s.focus ?? s.timed()[0]?.id, held = null, lap = -1e9
  const N = 120
  const stage = el('<div class="di-stage"><div class="di-mid"><p></p><small></small></div></div>', app)
  const angle = ms => { const d = new Date(ms); return ((d.getHours() % 12) * 60 + d.getMinutes() + d.getSeconds() / 60) / 720 * Math.PI * 2 - Math.PI / 2 }
  const size = (w, h) => ({ x: w / 2, y: h / 2, R: Math.min(w, h) / 2 - 24 })
  const c = dots(stage, (g, w, h, now) => {
    const { x, y, R } = size(w, h), a0 = angle(Date.now()), t = s.get(sel), shown = held?.at ?? t?.at
    const reach = shown ? (angle(shown) - a0 + Math.PI * 4) % (Math.PI * 2) / (Math.PI * 2) : 0
    for (let i = 0; i < N; i++) {
      const f = i / N, a = a0 + f * Math.PI * 2, lit = shown && f <= reach
      const sweep = clamp(1 - Math.abs((now - lap) / 900 - f) * 9)
      for (let k = 0; k < 3; k++) {
        const r = R - k * 8
        dot(g, x + Math.cos(a) * r, y + Math.sin(a) * r, lit || sweep ? 2.1 : 1.3, sweep ? YOU : lit ? held ? YOU : SYS : DIM, Math.max(sweep, lit ? .95 - k * .25 : .3))
      }
    }
    for (let k = -1; k < 6; k++) dot(g, x + Math.cos(a0) * (R + 8 - k * 7), y + Math.sin(a0) * (R + 8 - k * 7), 2.4, YOU)
    g.font = '500 12px DotSans'
    g.textAlign = 'center'
    g.textBaseline = 'middle'
    g.globalAlpha = 1
    g.fillStyle = DIM
    for (let i = 0; i < 12; i += 3) { const a = i / 6 * Math.PI - Math.PI / 2; g.fillText(i || 12, x + Math.cos(a) * (R + 16), y + Math.sin(a) * (R + 16)) }
    for (const v of s.timed()) {
      if (held?.t === v) continue
      const a = angle(v.at), r = R - 8, on = v.id === sel
      dot(g, x + Math.cos(a) * r, y + Math.sin(a) * r, 15, '#000')
      dot(g, x + Math.cos(a) * r, y + Math.sin(a) * r, on ? 11 : 8, on ? YOU : '#7f8ca3')
    }
    if (held?.at) {
      const a = angle(held.at), r = R - 8
      dot(g, x + Math.cos(a) * r, y + Math.sin(a) * r, 18, '#000')
      dot(g, x + Math.cos(a) * r, y + Math.sin(a) * r, 14, YOU)
    }
    const text = held ? held.at ? short(held.at) : '--:--' : t?.at ? countdown(t.at) : short(Date.now())
    const p = Math.floor(R / 34)
    digits(g, text, x - digitsWidth(text, p) / 2, y - p * 7 - 2, p, held ? YOU : t?.at ? SYS : YOU)
  })
  stage.prepend(c)
  const spot = i => {
    const r = c.getBoundingClientRect(), { x, y, R } = size(r.width, r.height)
    const dx = i.x - r.left - x, dy = i.y - r.top - y, d = Math.hypot(dx, dy)
    if (d < R * .45 || d > R + 60) return null
    const minutes = Math.round((Math.atan2(dy, dx) + Math.PI / 2 + Math.PI * 2) % (Math.PI * 2) / (Math.PI * 2) * 144) * 5
    const day = new Date()
    day.setHours(0, minutes, 0, 0)
    while (+day <= Date.now()) day.setTime(+day + 12 * H)
    return +day
  }
  const ghost = el('<div class="di-ghost" hidden></div>', app)
  const carry = (t, i) => {
    held = { t, at: spot(i) }
    const r = app.getBoundingClientRect()
    ghost.hidden = !!held.at
    ghost.textContent = t.title
    ghost.style.transform = `translate(${i.x - r.left}px, ${i.y - r.top}px) translate(-50%, -160%)`
    show()
  }
  const release = (i, off) => {
    const { t, at } = held, was = t.at
    held = null
    ghost.hidden = true
    if (!off && at) { sel = t.id; s.set(t, { at }) }
    else if (!off && was) s.set(t, { at: null }, 'Reminder off')
    show()
  }
  const near = i => {
    const r = c.getBoundingClientRect(), { x, y, R } = size(r.width, r.height)
    return s.timed().find(t => Math.hypot(i.x - r.left - x - Math.cos(angle(t.at)) * (R - 8), i.y - r.top - y - Math.sin(angle(t.at)) * (R - 8)) < 26)
  }
  const finish = t => {
    if (stage.classList.contains('going')) return
    dissolve(app, stage.querySelector('p'))
    stage.classList.add('going')
    lap = performance.now()
    setTimeout(() => {
      stage.classList.remove('going')
      sel = s.timed().find(x => x !== t)?.id
      s.set(t, { done: true }, 'Done')
    }, calm ? 0 : 650)
  }
  let grabbed
  stage.addEventListener('pointerdown', e => { grabbed = near({ x: e.clientX, y: e.clientY }) })
  drag(stage, {
    start: () => !!grabbed && void (sel = grabbed.id),
    move: i => carry(grabbed, i), end: release,
    tap: i => {
      const r = c.getBoundingClientRect(), { x, y, R } = size(r.width, r.height)
      if (grabbed) { sel = grabbed.id; show() }
      else if (s.get(sel) && Math.hypot(i.x - r.left - x, i.y - r.top - y) < R * .7) finish(s.get(sel))
    },
  })
  const pane = el('<div class="di-pane"><ul></ul></div>', app), ul = pane.firstElementChild
  const draw = keyed(ul, t => {
    const n = el(`<li class="di-row"><span class="handle">${grip}</span><span class="name"></span><output></output></li>`)
    const go = { move: i => carry(t, i), end: release, tap: () => { sel = t.id; show() } }
    drag(n, { ...go, start: i => i.e.pointerType === 'mouse' || !!i.e.target.closest?.('.handle') })
    n.ondragstart = () => false
    return n
  }, (n, t) => {
    n.classList.toggle('on', t.id === sel)
    n.classList.toggle('held', held?.t === t)
    n.querySelector('.name').textContent = t.title
    n.querySelector('output').textContent = t.at ? clock(t.at) : ''
  })
  function show() {
    if (!s.get(sel) || s.get(sel).done) sel = s.ready ? s.timed()[0]?.id : sel
    draw(s.sorted())
    const t = held?.t ?? s.get(sel)
    stage.querySelector('p').textContent = t && !t.done ? t.title : !s.ready ? '' : s.open().length ? 'Nothing timed' : 'All done'
    stage.querySelector('small').textContent = held ? held.at ? `in ${left(held.at)}` : 'Drop on the ring' : t && !t.done ? 'Tap to finish' : 'Drag a task onto the ring'
  }
  adder(pane, s, t => { sel = t.id; show() })
  s.on(show)
  every(app, () => held || show())
  show()
}

/* Deck: one task at a time. Right is done, left is later. */
function deck(app, s) {
  let order = [], pull = 0, gone = false
  const LATER = [['10 min', '10', () => Date.now() + 10 * MIN], ['30 min', '30', () => Date.now() + 30 * MIN], ['1 hour', '1:00', () => Date.now() + H],
    ['3 hours', '3:00', () => Date.now() + 3 * H], ['Tomorrow, 9 AM', '9:00', () => daily(9, 1)]]
  const top = el('<header class="de-top"></header>', app)
  dots(top, (g, w, h) => {
    const n = s.tasks.length, p = Math.min(18, w / Math.max(1, n)), done = s.tasks.filter(t => t.done).length
    for (let i = 0; i < n; i++) dot(g, i * p + 5, h / 2, i < done ? 4.5 : 3, i < done ? YOU : DIM, i < done ? 1 : .45)
  })
  const count = el('<p></p>', top)
  const table = el('<div class="de-table"><i></i><i></i><article class="de-card"><p class="name"></p><small></small></article></div>', app)
  const card = table.querySelector('article'), name = card.querySelector('p'), sub = card.querySelector('small')
  const now = () => order.map(s.get).find(t => t && !t.done)
  const step = () => { const n = Math.floor((-pull - 36) / 42); return n < 0 ? -1 : Math.min(n, LATER.length - 1) }
  const tick = [[2, 6], [3, 7], [4, 8], [5, 7], [6, 6], [7, 5], [8, 4], [9, 3], [10, 2]]
  card.prepend(dots(card, (g, w, h, time) => {
    const p = 10, cols = Math.floor(w / p), rows = Math.floor(h / p), x0 = (w - cols * p) / 2 + p / 2, y0 = (h - rows * p) / 2 + p / 2, t = now()
    const yes = clamp(pull / 130), no = clamp(-pull / 230)
    const label = pull < -36 ? LATER[step()][1] : t?.at && !yes ? countdown(t.at) : ''
    const P = label ? Math.min(12, Math.floor((w - 48) / 23)) : 14, dy = h * (label ? .24 : .17)
    for (let r = 0; r < rows; r++) for (let c = 0; c < cols; c++) {
      const yy = y0 + r * p
      if (yy > name.offsetTop - 12 || label && yy > dy - 14 && yy < dy + P * 7 + 14) continue
      const f = yes ? c / cols : 1 - c / cols, edge = (yes || no) * 1.25 - Math.sin(r * .7 + c * .3) * .05
      const lit = (yes || no) && f < edge ? clamp((edge - f) * 5) : 0
      const wave = calm || !t ? 0 : .06 * (1 + Math.sin(time / 1400 + c * .25 + r * .4))
      dot(g, x0 + c * p, y0 + r * p, 1.1 + lit * .7, lit ? yes ? YOU : SYS : DIM, lit ? .15 + lit * .3 : .1 + wave)
    }
    if (label) digits(g, label, (w - digitsWidth(label, P)) / 2, dy, P, SYS)
    else {
      const x = (w - 13 * P) / 2, y = dy, a = .16 + yes * .84
      tick.forEach(([c, r], i) => dot(g, x + c * P + P / 2, y + r * P + P / 2, P * .4, yes ? YOU : DIM, yes * 9 > i ? 1 : a * .8))
    }
  }))
  const place = (x, ms = 0) => {
    card.style.transition = ms ? `transform ${ms}ms cubic-bezier(.2,.8,.2,1), opacity ${ms}ms` : 'none'
    card.style.transform = `translateX(${x}px) rotate(${x / 34}deg)`
  }
  const leave = (dir, act) => {
    if (gone) return
    gone = true
    place(dir * (app.clientWidth * .8 + 160), calm ? 1 : 260)
    card.style.opacity = 0
    setTimeout(() => {
      pull = 0
      act()
      card.style.transition = 'none'
      card.style.transform = 'scale(.94) translateY(16px)'
      card.offsetWidth
      card.style.transition = 'transform .3s cubic-bezier(.2,.8,.2,1), opacity .2s'
      card.style.transform = 'none'
      card.style.opacity = 1
      gone = false
    }, calm ? 1 : 230)
  }
  const done = () => { const t = now(); if (!t) return; pull = 150; dissolve(app, name, { dx: 90, dy: -20 }); leave(1, () => s.set(t, { done: true }, 'Done')) }
  const later = i => {
    const t = now()
    if (!t) return
    leave(-1, () => { order = [...order.filter(id => id !== t.id), t.id]; s.set(t, { at: LATER[i][2]() }, `Later: ${LATER[i][0]}`) })
  }
  const skip = () => { const t = now(); if (t) { order = [...order.filter(id => id !== t.id), t.id]; show() } }
  drag(card, {
    start: () => !!now() && !gone,
    move: i => { pull = i.dx; place(i.dx); label() },
    end: (i, off) => {
      if (!off && pull > 110) return done()
      if (!off && step() >= 0) return later(step())
      pull = 0
      place(0, 260)
      label()
    },
  })
  const bar = el('<nav class="de-bar"><button>Later</button><button>Skip</button><button class="go">Done</button></nav>', app)
  bar.children[0].onclick = () => { pull = -60; later(0) }
  bar.children[1].onclick = skip
  bar.children[2].onclick = done
  app.tabIndex = -1
  app.addEventListener('keydown', e => {
    if (e.target.closest('input')) return
    const go = { ArrowRight: done, ArrowLeft: () => later(1), ArrowDown: skip }[e.key]
    if (go) { e.preventDefault(); go() }
  })
  function label() {
    const t = now()
    name.textContent = t?.title ?? (s.ready ? 'Clear' : '')
    name.classList.toggle('clear', !t)
    sub.textContent = !t ? s.ready ? 'Nothing left to do' : '' : pull > 110 ? 'Done' : step() >= 0 ? LATER[step()][0] : t.at ? `Reminder at ${clock(t.at)}` : 'No reminder'
  }
  function show() {
    const fresh = s.sorted().map(t => t.id).filter(id => !order.includes(id))
    order = [...fresh.sort((a, b) => (b === s.focus) - (a === s.focus)), ...order]
    const n = s.open().length
    count.textContent = s.ready ? `${n} left` : ''
    table.dataset.under = Math.min(2, Math.max(0, n - 1))
    bar.toggleAttribute('inert', !n)
    label()
  }
  adder(app, s)
  s.on(show)
  every(app, () => pull || label())
  show()
}

/* Pads: a launchpad. Tap to finish, slide to fill the pad with time. */
function pads(app, s) {
  let slide = null, wave = -1e9
  const top = el('<header class="pa-top"><h1></h1></header>', app), grid = el('<div class="pa-grid"></div>', app)
  const draw = keyed(grid, t => {
    const n = el('<div class="pad" role="checkbox" tabindex="0"><p class="name"></p><output></output></div>')
    const [name, out] = n.children
    let lit = t.done ? 1 : 0, last = 0
    n.prepend(dots(n, (g, w, h, now) => {
      const mine = slide?.t === t, p = 8, cols = Math.floor(w / p), rows = Math.floor(h / p), x0 = (w - (cols - 1) * p) / 2, y0 = (h - (rows - 1) * p) / 2
      const share = mine ? slide.share : t.done ? 0 : levelOf(t.at)
      lit = clamp(lit + (t.done ? 1 : -1) * Math.min(50, now - last) / (calm ? 1 : 380))
      last = now
      const from = mine ? 0 : name.offsetTop + name.offsetHeight + 8, to = mine ? h : out.offsetTop - 6
      for (let r = 0; r < rows; r++) for (let c = 0; c < cols; c++) {
        const x = x0 + c * p, y = y0 + r * p, inside = y > from && y < to, far = Math.hypot(c - cols / 2, r - rows / 2) / Math.hypot(cols / 2, rows / 2)
        const on = clamp(share * cols - c), up = clamp(ease(lit) * 2.4 - far * 1.4)
        const party = clamp(1 - Math.abs((now - wave) / 700 - far - n.offsetTop / 900) * 4)
        if (inside) dot(g, x, y, 1.1 + on * 1.1, on ? mine ? YOU : SYS : DIM, on ? mine ? .9 : .55 : .16)
        if (up) dot(g, x, y, up * 6.2 * (1 - party * .5), YOU)
      }
      if (mine) {
        const text = slide.m ? slide.m < 60 ? String(slide.m) : countdown(Date.now() + slide.m * MIN) : '0', P = Math.min(8, Math.floor((w - 24) / 22)), W = digitsWidth(text, P)
        const x = (w - W) / 2, y = (h - P * 7) / 2
        g.globalAlpha = 1
        g.fillStyle = '#111114'
        g.beginPath()
        g.roundRect(x - P * 1.5, y - P * 1.5, W + P * 3, P * 10, 10)
        g.fill()
        digits(g, text, x, y, P, YOU)
      }
    }))
    const tap = () => {
      s.set(t, { done: !t.done })
      if (!s.open().length) wave = performance.now()
    }
    const at = i => {
      const share = clamp(slide.from + i.dx / n.clientWidth)
      Object.assign(slide, { share, m: stopAt(share) })
      show()
    }
    drag(n, {
      start: i => { if (t.done || Math.abs(i.dy) > Math.abs(i.dx)) return false; slide = { t, from: levelOf(t.at) }; at(i) },
      move: at, tap,
      end: (i, off) => { const { m } = slide; slide = null; off ? show() : s.set(t, { at: m ? Date.now() + m * MIN : null }) },
    })
    n.onkeydown = e => {
      const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key]
      if (e.key === ' ' || e.key === 'Enter') { e.preventDefault(); tap() }
      if (d) { const m = STOPS[clamp(Math.round(levelOf(t.at) * (STOPS.length - 1)) + d, 0, STOPS.length - 1)]; s.set(t, { at: m ? Date.now() + m * MIN : null }) }
    }
    return n
  }, (n, t) => {
    n.classList.toggle('lit', t.done)
    n.classList.toggle('sliding', slide?.t === t)
    n.setAttribute('aria-checked', t.done)
    n.querySelector('.name').textContent = t.title
    n.querySelector('output').textContent = t.done ? 'Done' : t.at ? left(t.at) : ''
  })
  const clear = el('<button class="plain">Clear done</button>', top)
  clear.onclick = () => s.clear()
  function show() {
    draw(s.tasks)
    const n = s.open().length, done = s.tasks.length - n
    top.firstElementChild.textContent = n ? `${n} to go` : done ? 'All lit' : 'Todo'
    clear.hidden = !done
  }
  adder(app, s, () => grid.scrollTo({ top: 1e5, behavior: 'smooth' }))
  s.on(show)
  every(app, () => slide || show())
  show()
}

/* Tape: a dot is five minutes. The gap between tasks is the time you have. */
function tape(app, s) {
  const HOUR = 96, START = 74, HOURS = 14
  let held = null
  const view = el('<div class="ta-view"><div class="ta-tape"></div></div>', app), strip = view.firstElementChild
  strip.style.height = `${START + HOURS * HOUR + 60}px`
  const yOf = ms => START + Math.min(HOURS * H, Math.max(0, ms - Date.now())) / H * HOUR
  const X = 78
  dots(strip, (g, w, h, now) => {
    const t0 = Date.now(), next = s.timed()[0], end = held?.at ?? next?.at ?? 0
    g.font = '500 12px DotSans'
    g.textBaseline = 'middle'
    g.textAlign = 'right'
    const glint = calm ? -9 : (now / 1800 % 1) * 1.4 - .2
    for (let m = Math.ceil(t0 / (5 * MIN)) * 5 * MIN; m < t0 + HOURS * H; m += 5 * MIN) {
      const y = yOf(m), hour = m % H === 0, lit = m <= end, f = (m - t0) / Math.max(1, end - t0)
      dot(g, X, y, hour ? 3 : lit ? 2.3 : 1.6, lit ? held ? YOU : SYS : DIM, lit ? .55 + .45 * clamp(1 - Math.abs(f - glint) * 5) : hour ? .8 : .4)
      if (hour) {
        g.globalAlpha = 1
        g.fillStyle = DIM
        g.fillText(new Date(m).toLocaleTimeString([], { hour: 'numeric' }), X - 16, y)
      }
    }
    digits(g, short(t0), 16, 16, 5, YOU)
    dot(g, X, START - 6, 5, YOU)
    for (const n of strip.querySelectorAll('.ta-task')) {
      const y = +n.dataset.y, my = n.offsetTop + 22, on = held?.t.id === n.dataset.id
      for (let x = X + 8; x < n.offsetLeft - 3; x += 5) dot(g, x, y + (my - y) * clamp((x - X - 8) / 18), 1.3, on ? YOU : SYS, .8)
      dot(g, X, y, on ? 7 : 5, on ? YOU : SYS)
    }
  }, 'ta-dots')
  const tray = el('<div class="ta-tray"></div>', app)
  const ghost = el('<div class="di-ghost" hidden></div>', app)
  const spot = (i, grab) => {
    const v = view.getBoundingClientRect()
    if (i.y > v.bottom - 6 || i.y < v.top) return null
    const y = i.y - v.top + view.scrollTop - grab
    return Math.max(Date.now() + 5 * MIN, Math.round((Date.now() + (y - START) / HOUR * H) / (5 * MIN)) * 5 * MIN)
  }
  const edge = i => { const v = view.getBoundingClientRect(); if (i.y > v.bottom - 50) view.scrollTop += 6; else if (i.y < v.top + 50) view.scrollTop -= 6 }
  const chip = (n, t, grabOf) => {
    let grab = 0
    drag(n, {
      start: i => { if (!grabOf && Math.abs(i.dx) > Math.abs(i.dy)) return false; grab = grabOf ? i.y - i.dy - n.getBoundingClientRect().top - 22 : 0; held = { t, at: t.at } },
      move: i => {
        held.at = spot(i, grab)
        if (held.at) edge(i)
        const r = app.getBoundingClientRect()
        ghost.hidden = !!held.at && !!grabOf
        ghost.textContent = held.at ? `${t.title}, ${clock(held.at)}` : t.title
        ghost.style.transform = `translate(${i.x - r.left}px, ${i.y - r.top}px) translate(-50%, -160%)`
        show()
      },
      end: (i, off) => {
        const { at } = held
        held = null
        ghost.hidden = true
        off ? show() : s.set(t, { at })
      },
    })
  }
  const finish = (t, n) => { dissolve(app, n.querySelector('.name'), { dx: -50, dy: 0 }); s.set(t, { done: true }, 'Done') }
  const draw = keyed(strip, t => {
    const n = el(`<div class="ta-task" data-id="${esc(t.id)}">${mark(esc(t.title))}<span class="name"></span><output></output></div>`)
    n.querySelector('.mark').onclick = () => finish(t, n)
    chip(n, t, true)
    return n
  }, (n, t) => {
    const mine = held?.t === t
    n.classList.toggle('held', mine)
    n.querySelector('.name').textContent = t.title
    n.querySelector('output').textContent = mine ? clock(held.at) : left(t.at)
  })
  const pool = keyed(tray, t => {
    const n = el(`<div class="ta-chip">${grip}<span class="name"></span></div>`)
    chip(n, t, false)
    return n
  }, (n, t) => { n.querySelector('.name').textContent = t.title; n.classList.toggle('held', held?.t === t) })
  const canvas = strip.querySelector('canvas')
  function show() {
    const when = t => held?.t === t ? held.at : t.at
    const timed = s.open().filter(t => when(t) && (t.at || held?.t !== t)).sort((a, b) => when(a) - when(b))
    canvas.remove()
    const rows = draw(timed)
    let floor = 0
    for (const t of timed) {
      const n = rows.get(t.id), y = yOf(when(t)), top = Math.max(y - 22, floor)
      n.dataset.y = y
      n.style.top = `${top}px`
      floor = top + 50
    }
    strip.append(canvas)
    pool(s.open().filter(t => !t.at))
    tray.dataset.empty = s.open().some(t => !t.at) ? '' : 'Drag a task here to drop its time'
  }
  adder(app, s)
  s.on(show)
  every(app, () => held || show())
  show()
}

export default [
  { name: 'Scope', run: scope, icon: '<circle cx="292" cy="320" r="84" fill="#faf5eb"/><rect x="440" y="270" width="380" height="100" rx="50" fill="#faf5eb"/><circle cx="292" cy="540" r="56" fill="#b3c7e6"/><rect x="440" y="512" width="300" height="56" rx="28" fill="#797d85"/><circle cx="292" cy="730" r="56" fill="#b3c7e6"/><rect x="440" y="702" width="220" height="56" rx="28" fill="#797d85"/>' },
  { name: 'Dial', run: dial, icon: '<circle cx="512" cy="512" r="290" fill="none" stroke="#797d85" stroke-width="40"/><path d="M512 222A290 290 0 0 1 763 657" fill="none" stroke="#b3c7e6" stroke-width="40"/><circle cx="763" cy="657" r="116" fill="#faf5eb"/><circle cx="512" cy="222" r="64" fill="#b3c7e6"/>' },
  { name: 'Deck', run: deck, icon: '<rect x="300" y="236" width="400" height="520" rx="72" fill="#797d85" transform="rotate(-16 512 780)"/><rect x="316" y="252" width="400" height="520" rx="72" fill="#b3c7e6" transform="rotate(-4 512 780)"/><rect x="336" y="272" width="400" height="520" rx="72" fill="#faf5eb" transform="rotate(9 512 780)"/><path d="m444 536 66 66 122-134" fill="none" stroke="#000" stroke-width="56" stroke-linecap="round" stroke-linejoin="round" transform="rotate(9 512 780)"/>' },
  { name: 'Pads', run: pads, icon: '<rect x="232" y="232" width="260" height="260" rx="68" fill="#faf5eb"/><rect x="532" y="232" width="260" height="260" rx="68" fill="#2b2d33"/><rect x="232" y="532" width="260" height="260" rx="68" fill="#2b2d33"/><rect x="532" y="532" width="260" height="260" rx="68" fill="#b3c7e6"/>' },
  { name: 'Tape', run: tape, icon: '<circle cx="806" cy="316" r="40" fill="#faf5eb"/><circle cx="708" cy="414" r="40" fill="#faf5eb"/><circle cx="610" cy="512" r="40" fill="#faf5eb"/><circle cx="512" cy="610" r="40" fill="#faf5eb"/><circle cx="414" cy="708" r="40" fill="#faf5eb"/><circle cx="316" cy="610" r="40" fill="#faf5eb"/><circle cx="218" cy="512" r="40" fill="#faf5eb"/>' },
]
