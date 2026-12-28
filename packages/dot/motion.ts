export const reducedMotion = () => globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false
export const progress = (value: number, start: number, end: number) =>
  end === start ? 0 : Math.max(0, Math.min(1, (value - start) / (end - start)))

export function transition(element: Element, frames: Keyframe[], duration = 180) {
  return element.animate(frames, { duration: reducedMotion() ? 0 : duration, easing: 'ease-out' })
}

export function spring(from: number, to: number, update: (value: number) => void, speed = 14) {
  const start = performance.now()
  let frame: number
  function tick(now: number) {
    const t = Math.max(0, now - start) * Math.max(1, speed) / 1000
    if (reducedMotion() || t >= 10 || from === to) return update(to)
    frame = requestAnimationFrame(tick)
    update(to + (from - to) * (1 + t) * Math.exp(-t))
  }
  tick(start)
  return () => cancelAnimationFrame(frame)
}
