import { getDocument, TextLayer } from 'pdfjs-dist'
// Registers the main-thread handler before PDF.js can try to start a Worker.
import 'pdfjs-dist/build/pdf.worker.mjs'

const styles = `
.pdf-sheet { position: relative; background: white; overflow: hidden; color: black }
.pdf-sheet + .pdf-sheet { margin-top: 1rem }
.pdf-sheet canvas { position: absolute; inset: 0; width: 100%; height: 100% }
.pdf-sheet .textLayer {
  position: absolute; inset: 0; overflow: clip; line-height: 1; text-align: initial;
  letter-spacing: normal; word-spacing: normal; transform-origin: 0 0;
  text-size-adjust: none; -webkit-text-size-adjust: none; forced-color-adjust: none;
  --scale-round-x: 1px; --scale-round-y: 1px;
  user-select: text; -webkit-user-select: text;
}
.pdf-sheet [data-main-rotation="90"] { transform: rotate(90deg) translateY(-100%) }
.pdf-sheet [data-main-rotation="180"] { transform: rotate(180deg) translate(-100%, -100%) }
.pdf-sheet [data-main-rotation="270"] { transform: rotate(270deg) translateX(-100%) }
.pdf-sheet .textLayer :is(span, br) {
  color: transparent; position: absolute; white-space: pre; cursor: text; transform-origin: 0 0;
  -webkit-user-select: text; user-select: text;
  font-size: calc(var(--total-scale-factor) * var(--min-font-size) * var(--font-height));
  transform: rotate(var(--rotate, 0deg)) scaleX(var(--scale-x, 1)) scale(calc(1 / var(--min-font-size)));
}
.pdf-sheet .textLayer br { pointer-events: none }
.pdf-sheet .textLayer ::selection { background: #3794ff66 }
.pdf-sheet .textLayer mark { padding: 0; color: transparent; background: #ffad0080 }
`

// Browser caret hit testing can jump to the first line in the gaps between
// absolutely positioned spans. Snap the drag endpoints to nearby text.
function textPoint(root, event, start) {
  const x = event.clientX, y = event.clientY
  let distance = Infinity
  let lineDistance = Infinity
  let nearest
  for (const span of root.querySelectorAll('.textLayer span')) {
    if (!span.textContent.trim()) continue
    const rect = span.getBoundingClientRect()
    const dx = Math.max(rect.left - x, x - rect.right, 0)
    const dy = Math.max(rect.top - y, y - rect.bottom, 0)
    if (start && (dx > 12 || dy > 4)) continue
    if (dy < lineDistance || (dy === lineDistance && dx < distance)) {
      nearest = span
      lineDistance = dy
      distance = dx
      if (!dx && !dy) break
    }
  }
  if (!nearest) return
  const range = document.createRange()
  const walker = document.createTreeWalker(nearest, NodeFilter.SHOW_TEXT)
  let point
  distance = Infinity
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    for (let offset = 0; offset <= node.length; offset++) {
      range.setStart(node, offset)
      range.collapse(true)
      const rect = range.getBoundingClientRect()
      const score = Math.hypot(x - (rect.left + rect.right) / 2, y - (rect.top + rect.bottom) / 2)
      if (score < distance) {
        distance = score
        point = [node, offset]
      }
    }
  }
  return point
}

function selectText(root) {
  let anchor
  root.addEventListener('pointerdown', event => {
    if (event.pointerType !== 'mouse' || event.button || event.shiftKey) return
    anchor = textPoint(root, event, true)
    if (!anchor) return
    root.setPointerCapture(event.pointerId)
  })
  root.addEventListener('mousedown', event => {
    if (!anchor) return
    if (event.detail > 1) {
      anchor = null
      return
    }
    event.preventDefault()
    document.getSelection()?.collapse(...anchor)
  })
  root.addEventListener('pointermove', event => {
    if (!anchor || !root.hasPointerCapture(event.pointerId) || !anchor[0].isConnected) return
    const end = textPoint(root, event, false)
    if (end) document.getSelection()?.setBaseAndExtent(...anchor, ...end)
  })
  root.addEventListener('lostpointercapture', () => { anchor = null })
}

function highlight(sheet, hit) {
  const layer = sheet.layer
  if (!layer) return
  let first
  for (const [i, div] of layer.textDivs.entries()) {
    const text = layer.textContentItemsStr[i]
    if (div.firstElementChild) div.textContent = text
    if (!hit) continue
    const start = Math.max(0, hit.start - sheet.offsets[i])
    const end = Math.min(text.length, hit.end - sheet.offsets[i])
    if (start >= end) continue
    const mark = document.createElement('mark')
    mark.textContent = text.slice(start, end)
    div.replaceChildren(text.slice(0, start), mark, text.slice(end))
    first ??= mark
  }
  return first
}

async function textContent(sheet) {
  const content = await (sheet.content ??= sheet.page.getTextContent())
  if (!sheet.offsets) {
    sheet.text = ''
    sheet.offsets = content.items.map(item => {
      const offset = sheet.text.length
      sheet.text += item.str + (item.hasEOL ? '\n' : '')
      return offset
    })
    sheet.text = sheet.text.replace(/\s/g, ' ')
  }
  return content
}

function release(sheet) {
  sheet.task?.cancel()
  sheet.layer?.cancel()
  if (sheet.canvas) sheet.canvas.width = sheet.canvas.height = 0
  sheet.task = sheet.layer = sheet.canvas = sheet.pending = null
  sheet.node.replaceChildren()
  sheet.page.cleanup()
}

export async function mount(host, bytes, { signal, page = 1 }) {
  signal?.throwIfAborted()
  const loading = getDocument({
    data: bytes.slice(), isEvalSupported: false, useWorkerFetch: false, useWasm: false,
  })
  const root = document.createElement('div')
  selectText(root)
  const style = document.createElement('style')
  style.textContent = styles
  root.append(style)
  const sheets = new Map()
  let observer, resize, disposed = false
  let zoom = 1, width = 0
  let query = '', hits = [], index = -1, revision = 0

  function dispose() {
    if (disposed) return
    disposed = true
    revision++
    signal?.removeEventListener('abort', dispose)
    observer?.disconnect()
    resize?.disconnect()
    root.remove()
    for (const sheet of sheets.values()) release(sheet)
    sheets.clear()
    hits = []
    loading.destroy().catch(() => {})
  }

  async function paint(sheet) {
    const { node, page } = sheet
    const viewport = page.getViewport({ scale: width / sheet.width })
    const { width: w, height: h } = viewport
    const ratio = Math.min(devicePixelRatio, Math.sqrt(12_000_000 / (w * h)), 8192 / Math.max(w, h))
    const canvas = sheet.canvas = document.createElement('canvas')
    canvas.width = Math.ceil(w * ratio)
    canvas.height = Math.ceil(h * ratio)
    canvas.setAttribute('aria-hidden', 'true')
    node.replaceChildren(canvas)
    const task = sheet.task = page.render({
      canvas, viewport, transform: [ratio, 0, 0, ratio, 0, 0],
    })
    try {
      const [, content] = await Promise.all([task.promise, textContent(sheet)])
      if (task !== sheet.task) return
      const container = document.createElement('div')
      container.className = 'textLayer'
      container.style.setProperty('--total-scale-factor', viewport.scale * viewport.userUnit)
      node.append(container)
      const layer = sheet.layer = new TextLayer({ container, viewport, textContentSource: content })
      await layer.render()
      if (task === sheet.task && hits[index]?.sheet === sheet) highlight(sheet, hits[index])
    } catch (error) {
      if (task !== sheet.task) return
      node.textContent = `Unable to render page ${page.pageNumber}.`
      throw error
    }
  }

  function render(sheet) {
    return sheet.pending ??= paint(sheet)
  }

  function layout() {
    const next = Math.max(1, host.clientWidth) * zoom
    if (width === next) return
    width = next
    root.style.width = `${width}px`
    for (const sheet of sheets.values()) {
      if (!sheet.pending) continue
      release(sheet)
      if (sheet.visible) render(sheet).catch(() => {})
    }
  }

  async function search(value, direction = 1) {
    const current = ++revision
    const term = value.trim().replace(/\s/g, ' ')
    const previous = hits[index]
    if (term !== query) {
      const found = []
      if (term) {
        const pattern = new RegExp(term.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'giu')
        for (const sheet of sheets.values()) {
          await textContent(sheet)
          if (revision !== current) throw new DOMException('Search cancelled', 'AbortError')
          for (const match of sheet.text.matchAll(pattern)) {
            found.push({ sheet, start: match.index, end: match.index + match[0].length })
          }
        }
      }
      query = term
      hits = found
      index = -1
    }
    if (previous) highlight(previous.sheet, null)
    if (!hits.length) return { current: 0, total: 0 }
    index = direction < 0 ? (index <= 0 ? hits.length - 1 : index - 1) : (index + 1) % hits.length
    const hit = hits[index]
    if (!hit.sheet.visible) hit.sheet.node.scrollIntoView({ block: 'center' })
    await render(hit.sheet)
    if (revision !== current) throw new DOMException('Search cancelled', 'AbortError')
    highlight(hit.sheet, hit)?.scrollIntoView({ block: 'center', inline: 'center' })
    return { current: index + 1, total: hits.length }
  }

  signal?.addEventListener('abort', dispose, { once: true })
  try {
    const pdf = await loading.promise
    signal?.throwIfAborted()
    const initial = Math.min(pdf.numPages, Math.max(1, Math.trunc(page) || 1))
    let start
    for (let n = 1; n <= pdf.numPages; n++) {
      const page = await pdf.getPage(n)
      signal?.throwIfAborted()
      const { width, height } = page.getViewport({ scale: 1 })
      const node = document.createElement('div')
      node.className = 'pdf-sheet'
      node.style.aspectRatio = `${width} / ${height}`
      node.setAttribute('aria-label', `Page ${n}`)
      root.append(node)
      const sheet = { page, node, width }
      sheets.set(node, sheet)
      if (n === initial) start = sheet
    }
    host.replaceChildren(root)
    layout()
    if (initial > 1) start.node.scrollIntoView({ block: 'start' })
    await render(start)
    signal?.throwIfAborted()
    observer = new IntersectionObserver(entries => {
      if (disposed) return
      for (const entry of entries) {
        const sheet = sheets.get(entry.target)
        sheet.visible = entry.isIntersecting
        if (sheet.visible) render(sheet).catch(() => {})
        else if (sheet.pending) release(sheet)
      }
    }, { rootMargin: '600px' })
    for (const node of sheets.keys()) observer.observe(node)
    resize = new ResizeObserver(layout)
    resize.observe(host)
    return {
      setZoom(scale) {
        if (disposed || !Number.isFinite(scale)) return
        zoom = Math.max(1, Math.min(4, scale))
        layout()
      },
      search,
      dispose,
    }
  } catch (error) {
    dispose()
    signal?.throwIfAborted()
    throw error
  }
}
