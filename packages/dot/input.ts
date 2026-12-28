type PointerHandlers = {
  start?: (event: PointerEvent) => void
  move: (event: PointerEvent) => void
  end?: (event: PointerEvent) => void
  cancel?: () => void
}

export function drag(node: Element, handlers: PointerHandlers) {
  const controller = new AbortController()
  let pointer: number | undefined
  function release() {
    const id = pointer
    pointer = undefined
    if (id != null && node.hasPointerCapture(id)) node.releasePointerCapture(id)
  }
  function handle(e: Event) {
    const event = e as PointerEvent
    if (event.type === 'pointerdown') {
      if (pointer != null || event.button !== 0 || !event.isPrimary) return
      node.setPointerCapture(event.pointerId)
      pointer = event.pointerId
      handlers.start?.(event)
    } else if (event.pointerId === pointer) {
      if (event.type === 'pointermove') return handlers.move(event)
      release()
      if (event.type === 'pointerup') handlers.end?.(event)
      else handlers.cancel?.()
    }
  }
  for (const name of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel', 'lostpointercapture']) {
    node.addEventListener(name, handle, { signal: controller.signal })
  }
  return () => { controller.abort(); release() }
}

export function shortcuts(root: HTMLElement, actions: Record<string, (event: KeyboardEvent) => void>) {
  function handle(event: KeyboardEvent) {
    if (event.defaultPrevented || event.isComposing || event.altKey || event.metaKey || event.ctrlKey) return
    if (event.key !== 'Escape' && (event.target as HTMLElement).closest('input,textarea,select,[contenteditable],[role=slider]')) return
    if (Object.hasOwn(actions, event.key)) {
      event.preventDefault()
      actions[event.key](event)
    }
  }
  root.addEventListener('keydown', handle)
  return () => root.removeEventListener('keydown', handle)
}

export function directionalFocus(root: HTMLElement, key: string) {
  const source = root.ownerDocument.activeElement
  if (!source || !root.contains(source) || !/^Arrow(Left|Right|Up|Down)$/.test(key)) return false
  const origin = source.getBoundingClientRect()
  const horizontal = key === 'ArrowLeft' || key === 'ArrowRight'
  const sign = key === 'ArrowLeft' || key === 'ArrowUp' ? -1 : 1
  let best = Infinity, target: HTMLElement | undefined
  for (const item of root.querySelectorAll<HTMLElement>('a[href],button,input,select,textarea,[tabindex]')) {
    if (item.tabIndex < 0 || item.matches(':disabled') || item.closest('[inert],[hidden]') || !item.checkVisibility({ visibilityProperty: true })) continue
    const rect = item.getBoundingClientRect()
    const dx = rect.left - origin.left + (rect.width - origin.width) / 2
    const dy = rect.top - origin.top + (rect.height - origin.height) / 2
    const ahead = sign * (horizontal ? dx : dy)
    const score = ahead + 2 * Math.abs(horizontal ? dy : dx)
    if (ahead > 0 && score < best) {
      best = score
      target = item
    }
  }
  target?.focus()
  return !!target
}
