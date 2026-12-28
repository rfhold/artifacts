export { viewport as imageViewport } from './spatial.ts'

export function playback(element: HTMLMediaElement, signal?: AbortSignal) {
  const controller = new AbortController()
  const controls = element.controls
  let url: string | undefined, stream: MediaStream | undefined
  function stop() {
    if (controller.signal.aborted) return
    element.pause()
    stream?.getTracks().forEach(track => track.stop())
    stream = undefined
    element.srcObject = null
    element.removeAttribute('src')
    element.load()
    if (url) URL.revokeObjectURL(url)
    url = undefined
  }
  function dispose() {
    if (controller.signal.aborted) return
    stop()
    controller.abort()
    signal?.removeEventListener('abort', dispose)
    element.controls = controls
  }
  element.controls = true
  const doc = element.ownerDocument
  doc.addEventListener('visibilitychange', () => { if (doc.hidden) stop() }, { signal: controller.signal })
  doc.defaultView?.addEventListener('pagehide', dispose, { signal: controller.signal })
  if (signal?.aborted) dispose()
  else signal?.addEventListener('abort', dispose, { once: true })
  return {
    attach(source: MediaStream | Blob) {
      if (controller.signal.aborted || doc.hidden) throw Error('Media session unavailable')
      stop()
      if (source instanceof Blob) element.src = url = URL.createObjectURL(source)
      else element.srcObject = stream = source
    },
    play() {
      if (controller.signal.aborted || doc.hidden) throw Error('Media session unavailable')
      return element.play()
    },
    pause() { if (!controller.signal.aborted) element.pause() },
    seek(seconds: number) {
      if (controller.signal.aborted) throw Error('Media session unavailable')
      if (!Number.isFinite(element.duration)) throw Error('No seekable recording')
      element.currentTime = Math.max(0, Math.min(element.duration, seconds))
    },
    stop, dispose,
  }
}
