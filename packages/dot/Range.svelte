<script lang="ts">
  import type { Numeric } from './controls'
  import DialFace from './DialFace.svelte'
  let { label, value, min = 0, max = 100, step = 1, format = String,
    onPreview, onChange, disabled, pending, dial = false }: Numeric & { dial?: boolean } = $props()
  let preview = $state<number>()
  const current = $derived(preview ?? value)
  const blocked = $derived(!!disabled || !!pending || max <= min || step <= 0)
  $effect(() => {
    if (blocked) preview = undefined
  })
  function show(next: number) {
    preview = next
    onPreview?.(next)
  }
  function commit(next: number) {
    preview = undefined
    if (!blocked && next !== value) onChange(next)
  }
  function cancel() {
    preview = undefined
    onPreview?.(value)
  }
  function snap(next: number) {
    const steps = Math.max(0, Math.min(Math.floor((max - min) / step + 1e-9), Math.round((next - min) / step)))
    return Number((min + steps * step).toPrecision(14))
  }
</script>

<div aria-busy={!!pending}>
  <span>{label}: <output>{format(current)}</output>{pending ? ' · Pending' : ''}</span>
  {#if dial}
    <DialFace {min} {max} {blocked} {current} {snap} {show} {commit} {cancel} />
  {/if}
  <div class="dot-row">
    {#if dial}
      <button type="button" aria-label={`Decrease ${label}`} disabled={blocked || current <= min}
        onclick={() => commit(snap(current - step))}>−</button>
    {/if}
    <input type="range" aria-label={label} aria-valuetext={format(current)} {min} {max} {step}
      value={current} disabled={blocked}
      oninput={event => show(event.currentTarget.valueAsNumber)}
      onchange={event => commit(event.currentTarget.valueAsNumber)}
      onpointercancel={cancel} />
    {#if dial}
      <button type="button" aria-label={`Increase ${label}`} disabled={blocked || snap(current + step) === current}
        onclick={() => commit(snap(current + step))}>+</button>
    {/if}
  </div>
</div>
