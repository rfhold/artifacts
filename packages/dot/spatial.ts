import { drag } from './input.ts'

export type Point = { x: number; y: number }
export type View = Point & { scale: number }
export type Region = Point & { id: string; label: string; width: number; height: number }

export function project(view: View, screen: Point) {
  return { x: (screen.x - view.x) / view.scale, y: (screen.y - view.y) / view.scale }
}

export function zoom(view: View, anchor: Point, factor: number): View {
  const scale = Math.max(.25, Math.min(8, view.scale * factor))
  const local = project(view, anchor)
  return { x: anchor.x - local.x * scale, y: anchor.y - local.y * scale, scale }
}

export function hitTest(regions: Region[], point: Point) {
  return regions.findLast(r => point.x >= r.x && point.y >= r.y &&
    point.x < r.x + r.width && point.y < r.y + r.height)
}

export function viewport(frame: HTMLElement, layer: HTMLElement | SVGElement, onTap?: (point: Point) => void) {
  const initial = { x: 0, y: 0, scale: 1 }
  let view = initial, start = initial, origin: Point
  const before = { transform: layer.style.transform, origin: layer.style.transformOrigin, touch: frame.style.touchAction }
  function set(next: View) {
    view = next
    layer.style.transform = `translate(${next.x}px,${next.y}px) scale(${next.scale})`
  }
  const pan = (x: number, y: number) => set({ ...view, x: view.x + x, y: view.y + y })
  frame.style.touchAction = 'none'
  layer.style.transformOrigin = '0 0'
  const release = drag(frame, {
    start(event) {
      origin = { x: event.clientX, y: event.clientY }
      start = view
    },
    move(event) {
      set({ ...start, x: start.x + event.clientX - origin.x, y: start.y + event.clientY - origin.y })
    },
    end(event) {
      if (Math.hypot(event.clientX - origin.x, event.clientY - origin.y) > 4) return
      set(start)
      const rect = frame.getBoundingClientRect()
      onTap?.(project(view, { x: event.clientX - rect.left, y: event.clientY - rect.top }))
    },
    cancel: () => set(start),
  })
  return {
    pan,
    zoom: (factor: number, anchor = { x: frame.clientWidth / 2, y: frame.clientHeight / 2 }) =>
      set(zoom(view, anchor, factor)),
    reset: () => set(initial),
    current: () => ({ ...view }),
    dispose() {
      release()
      frame.style.touchAction = before.touch
      layer.style.transformOrigin = before.origin
      layer.style.transform = before.transform
    },
  }
}

export function floorPlan(regions: Region[], select: (id: string) => void) {
  const ns = 'http://www.w3.org/2000/svg'
  const svg = document.createElementNS(ns, 'svg')
  const list = document.createElement('div')
  list.className = 'dot-row'
  svg.setAttribute('aria-hidden', 'true')
  let width = 1, height = 1
  for (const room of regions) {
    const { x, y, id, label } = room
    width = Math.max(width, room.width + x)
    height = Math.max(height, room.height + y)
    const group = document.createElementNS(ns, 'g')
    const rect = document.createElementNS(ns, 'rect')
    for (const key of ['x', 'y', 'width', 'height'] as const) rect.setAttribute(key, String(room[key]))
    rect.setAttribute('stroke', 'currentColor')
    rect.setAttribute('fill', 'var(--plate, Canvas)')
    const text = document.createElementNS(ns, 'text')
    text.setAttribute('x', String(x + room.width / 2))
    text.setAttribute('y', String(y + room.height / 2))
    text.setAttribute('text-anchor', 'middle')
    text.setAttribute('fill', 'currentColor')
    text.textContent = label
    group.append(rect, text)
    const button = document.createElement('button')
    button.type = 'button'
    button.textContent = label
    group.onclick = button.onclick = () => select(id)
    svg.append(group)
    list.append(button)
  }
  svg.setAttribute('viewBox', `0 0 ${width} ${height}`)
  return { svg, list }
}
