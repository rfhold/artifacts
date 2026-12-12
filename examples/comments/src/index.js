import { context } from 'shell:context'
import { navigation } from 'shell:navigation'
import { conversations, matches, message, threadRoute, timestamp } from './threads.js'
import { styles } from './styles.js'

function node(tag, text, className = '') {
  const element = document.createElement(tag)
  element.className = className
  element.textContent = text
  return element
}

const anchorKey = (resource, anchor) => JSON.stringify([resource, anchor])

function uuid() {
  if (crypto.randomUUID) return crypto.randomUUID()
  const bytes = crypto.getRandomValues(new Uint8Array(16))
  bytes[6] = (bytes[6] & 15) | 64
  bytes[8] = (bytes[8] & 63) | 128
  const hex = Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('')
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
}

export function createComments({ binding = 'comments' } = {}) {
  const store = context.store(binding, 'conversations')
  const host = document.createElement('div')
  const shadow = host.attachShadow({ mode: 'open' })
  shadow.innerHTML = `
    <style>${styles}</style>
    <div class="markers"></div>
    <aside hidden aria-label="Comments">
      <header><button class="back">All comments</button><h2>Comments</h2><button class="close" aria-label="Close comments">×</button></header>
      <p role="status"></p>
      <div class="filters"><select aria-label="Thread status"><option>Open</option><option>Resolved</option><option>All</option></select><small></small></div>
      <div class="content"></div>
      <form>
        <input maxlength="60" autocomplete="nickname" aria-label="Display name" placeholder="Display name (optional)">
        <textarea required rows="3" maxlength="4000" aria-label="Comment"></textarea>
        <footer><button type="button" class="resolve"></button><button class="submit"></button></footer>
      </form>
      <p role="alert"></p>
    </aside>`
  document.body.append(host)
  const $ = selector => shadow.querySelector(selector)
  const panel = $('aside')
  const content = $('.content')
  const textarea = $('textarea')
  const abort = new AbortController()
  const { signal } = abort
  const attachments = new Set()
  const pins = new Map()
  let threads = []
  let active, filter, pending, returnFocus, frame, animation
  let loading = true
  let busy = false
  let readError = ''
  let writeError = ''
  let fingerprint

  const db = conversations({ ...store, artifactId: context.artifactId }, rows => {
    loading = false
    threads = rows
    if (active) active = rows.find(row => row.id === active.id) || active
    sync()
    tryJump()
    render()
  }, error => {
    readError = error
    render()
  })

  function render() {
    if (panel.hidden) return
    $('p[role=alert]').textContent = writeError || readError
    $('h2').textContent = active ? (active.revision ? 'Thread' : 'New comment') : 'Comments'
    $('.back').hidden = !active
    $('.filters').hidden = !!active
    $('form').hidden = !active
    $('.resolve').hidden = !active?.revision
    $('.resolve').textContent = active?.resolved ? 'Reopen' : 'Resolve'
    $('.submit').textContent = active?.revision ? 'Reply' : 'Post comment'
    textarea.placeholder = active?.revision ? 'Write a reply…' : 'Add a comment…'
    for (const control of $('form').elements) control.disabled = busy
    const missing = active && !pins.has(anchorKey(active.resourceId, active.anchor))
    $('p[role=status]').textContent = loading && !readError ? 'Loading comments…'
      : missing ? 'Original location unavailable. Showing the saved excerpt.' : ''
    const status = $('select').value
    const rows = active ? [active] : threads.filter(t => matches(t, filter) &&
      (status === 'All' || t.resolved === (status === 'Resolved')))
    const next = JSON.stringify([active?.id, rows.map(t => [t.id, t.revision]), filter, status, loading])
    if (next === fingerprint) return
    fingerprint = next
    content.replaceChildren()
    if (!active) {
      $('.filters small').textContent = filter?.scope ?? filter?.pathPrefix ?? filter?.resourceId ?? 'All resources'
      if (!rows.length && !loading) content.append(node('p', 'No matching conversations yet.'))
      for (const t of rows) {
        const button = node('button', '', 'card')
        const last = t.messages.at(-1)
        button.append(node('small', `${t.title} · ${t.resolved ? 'Resolved' : 'Open'} · ${t.messages.length}`),
          node('blockquote', t.excerpt), node('strong', last.author), node('span', last.body))
        button.onclick = () => jump(t)
        content.append(button)
      }
    } else {
      content.append(node('small', active.title), node('blockquote', active.excerpt))
      for (const m of active.messages) {
        const entry = node('article', '')
        entry.append(node('strong', m.author), node('small', timestamp(m.at)), node('p', m.body))
        content.append(entry)
      }
      content.scrollTop = content.scrollHeight
    }
  }

  function show(thread) {
    if (panel.hidden) returnFocus = shadow.activeElement || document.activeElement
    if (thread?.id !== active?.id) textarea.value = ''
    active = thread
    panel.hidden = false
    writeError = ''
    render()
    if (active) textarea.focus({ preventScroll: true })
    else $('select').focus()
  }

  function openPanel(options = {}) {
    pending = undefined
    filter = options
    $('select').value = 'Open'
    show()
  }

  function close() {
    panel.hidden = true
    pending = undefined
    returnFocus?.focus({ preventScroll: true })
  }

  function tryJump() {
    if (!pending || loading) return
    const thread = threads.find(t => t.id === pending)
    if (!thread) {
      openPanel()
      writeError = 'This conversation is unavailable.'
      render()
      return
    }
    if (panel.hidden || active?.id !== thread.id) show(thread)
    const pin = pins.get(anchorKey(thread.resourceId, thread.anchor))
    if (!pin?.target.getClientRects().length) return
    pending = undefined
    pin.target.scrollIntoView({ block: 'center', inline: 'nearest' })
    animation?.cancel()
    animation = pin.target.animate([
      { outline: '3px solid #008574', backgroundColor: '#bff6e8' },
      { outline: '3px solid transparent' },
    ], 2400)
  }

  function jump(thread) {
    try {
      const route = threadRoute(thread)
      if (route !== navigation.current()) navigation.push(route)
      else {
        pending = thread.id
        tryJump()
      }
    } catch (error) {
      show(thread)
      writeError = String(error)
      render()
    }
  }

  const unsubscribe = navigation.subscribe(route => {
    const id = route.split('#')[1]?.match(/^comment=([\w%-]+)$/)?.[1]
    pending = undefined
    if (id) {
      try { pending = decodeURIComponent(id) } catch { return }
      tryJump()
    }
  })

  async function save(thread, posting = false) {
    if (busy) return
    busy = true
    writeError = ''
    render()
    try {
      const saved = await db.save(thread)
      if (signal.aborted) return
      threads = [saved, ...threads.filter(t => t.id !== saved.id)]
      if (active?.id === thread.id) {
        active = saved
        if (posting) textarea.value = ''
      }
      sync()
    } catch (error) {
      writeError = `Could not save. Check for newer replies and retry. ${error}`
    } finally {
      busy = false
      render()
    }
  }

  $('.close').onclick = close
  $('.back').onclick = () => { pending = undefined; show() }
  $('select').onchange = render
  $('.resolve').onclick = () => save({ ...active, resolved: !active.resolved })
  $('form').onsubmit = event => {
    event.preventDefault()
    if (!textarea.value.trim()) return
    const reply = message($('input').value, textarea.value)
    save({ ...active, resolved: false, messages: [...active.messages, reply] }, true)
  }
  shadow.addEventListener('keydown', event => {
    if (event.key === 'Escape' && !panel.hidden) close()
    if (event.target === textarea && event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault()
      $('form').requestSubmit()
    }
  })

  function createPin(target, resource, anchor) {
    const button = node('button', '', 'pin')
    const label = node('span', '')
    const preview = node('span', '', 'preview')
    button.append(label, preview)
    $('.markers').append(button)
    const pin = { target, button, label, preview }
    button.onclick = () => {
      filter = { resourceId: resource.id }
      if (pin.thread) return jump(pin.thread)
      pending = undefined
      show({
        artifactId: context.artifactId, artifactTitle: context.title,
        origin: context.origin, id: `${context.artifactId}:${uuid()}`,
        resourceId: resource.id, title: resource.title, path: resource.path, scopes: resource.scopes ?? [],
        anchor, excerpt: target.textContent.trim().replace(/\s+/g, ' ').slice(0, 180),
        messages: [], resolved: false,
      })
    }
    return pin
  }

  function position() {
    frame = undefined
    for (const { target, button } of pins.values()) {
      const rect = target.getBoundingClientRect()
      let top = Math.max(0, rect.top)
      let bottom = Math.min(innerHeight, rect.bottom)
      let left = Math.max(0, rect.left)
      let right = Math.min(innerWidth, rect.right)
      for (let el = target.parentElement; el && el !== document.body; el = el.parentElement) {
        const style = getComputedStyle(el)
        if (style.overflowX === 'visible' && style.overflowY === 'visible') continue
        const bounds = el.getBoundingClientRect()
        if (style.overflowY !== 'visible') {
          top = Math.max(top, bounds.top + el.clientTop)
          bottom = Math.min(bottom, bounds.top + el.clientTop + el.clientHeight)
        }
        if (style.overflowX !== 'visible') {
          left = Math.max(left, bounds.left + el.clientLeft)
          right = Math.min(right, bounds.left + el.clientLeft + el.clientWidth)
        }
      }
      button.hidden = bottom <= top || right <= left
      if (button.hidden) continue
      button.style.top = `${Math.max(4, top)}px`
      button.style.left = `${Math.min(innerWidth - 36, right)}px`
      button.classList.toggle('above', rect.top > innerHeight / 2)
      button.classList.toggle('left', rect.right < 300)
    }
    tryJump()
  }

  function schedule() {
    frame ??= requestAnimationFrame(position)
  }

  const resize = new ResizeObserver(schedule)
  function sync() {
    const current = new Set()
    const byAnchor = new Map()
    for (const t of threads) {
      const key = anchorKey(t.resourceId, t.anchor)
      if (!byAnchor.has(key) || (byAnchor.get(key).resolved && !t.resolved)) byAnchor.set(key, t)
    }
    for (const { root, selector, getAnchor, resource } of attachments) {
      const targets = [...root.querySelectorAll(selector)]
      if (root.matches?.(selector)) targets.unshift(root)
      for (const target of targets) {
        const value = getAnchor(target)
        if (value == null || value === '') continue
        const anchor = String(value)
        const key = anchorKey(resource.id, anchor)
        if (current.has(key)) continue
        current.add(key)
        let pin = pins.get(key)
        if (pin?.target !== target) {
          if (pin) { pin.button.remove(); resize.unobserve(pin.target) }
          pin = createPin(target, resource, anchor)
          pins.set(key, pin)
          resize.observe(target)
        }
        const t = byAnchor.get(key)
        pin.thread = t
        pin.button.classList.toggle('existing', !!t)
        pin.button.classList.toggle('resolved', !!t?.resolved)
        pin.button.ariaLabel = `${t ? 'View comments' : 'Add comment'}: ${target.textContent.trim().slice(0, 60)}`
        pin.label.textContent = t ? (t.resolved ? '✓' : t.messages.length) : '+'
        pin.preview.textContent = t ? t.messages.slice(-3).map(m => `${m.author}: ${m.body}`).join('\n') : 'Add comment'
      }
    }
    for (const [key, pin] of pins) {
      if (current.has(key)) continue
      pin.button.remove()
      resize.unobserve(pin.target)
      pins.delete(key)
    }
    schedule()
    render()
  }

  function attach(root, { resource, selector = '[data-comment-id]', getAnchor = el => el.dataset.commentId }) {
    const observer = new MutationObserver(sync)
    observer.observe(root, { childList: true, attributes: true, characterData: true, subtree: true })
    const attachment = { root, resource, selector, getAnchor, observer }
    attachments.add(attachment)
    sync()
    return {
      destroy() {
        observer.disconnect()
        if (attachments.delete(attachment)) sync()
      },
    }
  }

  document.addEventListener('pointerover', event => {
    const path = event.composedPath()
    for (const pin of pins.values()) {
      pin.button.classList.toggle('hover', path.includes(pin.target) || path.includes(pin.button))
    }
  }, { signal, capture: true })
  window.addEventListener('scroll', schedule, { signal, capture: true, passive: true })
  window.addEventListener('resize', schedule, { signal })

  function destroy() {
    abort.abort()
    unsubscribe()
    db.destroy()
    for (const { observer } of attachments) observer.disconnect()
    attachments.clear()
    resize.disconnect()
    cancelAnimationFrame(frame)
    animation?.cancel()
    pins.clear()
    host.remove()
  }

  return { attach, openPanel, close, panel, element: host, destroy }
}

export default createComments
