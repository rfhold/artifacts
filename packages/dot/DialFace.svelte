<script lang="ts">
  import { drag } from './input'
  import { progress } from './motion'
  let { min, max, current, blocked, snap, show, commit, cancel }: {
    min: number; max: number; current: number; blocked: boolean
    snap: (n: number) => number; show: (n: number) => void; commit: (n: number) => void; cancel: () => void
  } = $props()
  const angle = $derived(progress(current, min, max) * 270 - 135)
  let face: SVGSVGElement
  function position(event: PointerEvent) {
    const rect = face.getBoundingClientRect()
    const x = event.clientX - rect.left - rect.width / 2
    const y = event.clientY - rect.top - rect.height / 2
    if (Math.hypot(x, y) < rect.width * .12) return current
    const ratio = progress(Math.atan2(x, -y) * 180 / Math.PI, -135, 135)
    return snap(min + ratio * (max - min))
  }
  $effect(() => {
    if (!blocked) return drag(face, {
      start: e => show(position(e)), move: e => show(position(e)),
      end: e => commit(position(e)), cancel,
    })
  })
</script>

<svg bind:this={face} class="dot-dial" aria-hidden="true" viewBox="0 0 100 100" width="120" height="120">
  <path d="M20.3 79.7a42 42 0 1 1 59.4 0" fill="none" stroke="currentColor" stroke-width="4" />
  <path d="M50 16V44" transform={`rotate(${angle} 50 50)`} stroke="currentColor" stroke-linecap="round" stroke-width="6" />
</svg>
