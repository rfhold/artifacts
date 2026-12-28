<script lang="ts">
  import { plot, nearest, type Point } from './series'
  import { drag } from './input'
  import { progress } from './motion'

  let { points, label, cursor, onCursor, format = String,
    formatTime = (time: number) => new Date(time).toLocaleString() }: {
    points: Point[]; label: string; cursor?: number; onCursor?: (time: number) => void
    format?: (value: number) => string; formatTime?: (time: number) => string
  } = $props()
  let selected = $state<number>()
  const series = $derived(plot(points))
  const index = $derived(nearest(points, cursor ?? selected ?? series.end))
  const sample = $derived(series.samples[index])
  let chart = $state<SVGSVGElement>()
  let expanded = $state(false)
  function describe(p: typeof sample) {
    return `${formatTime(p.time)} · ${p.y == null ? 'Unavailable' : format(p.value!)}`
  }
  function select(i: number) {
    selected = points[i].time
    onCursor?.(selected)
  }
  function seek(event: PointerEvent) {
    const rect = chart!.getBoundingClientRect()
    select(nearest(points, series.start + progress(event.clientX, rect.left, rect.right) * (series.end - series.start)))
  }
  $effect(() => {
    if (chart) return drag(chart, { start: seek, move: seek })
  })
</script>

<figure>
  <figcaption>{label}: {sample ? describe(sample) : 'Unavailable'}</figcaption>
  {#if sample}
    <svg bind:this={chart} class="dot-chart" viewBox="0 0 300 80" aria-hidden="true">
      <path d={series.path} stroke="currentColor" stroke-linecap="round" stroke-width="2" fill="none" />
      <line x1={sample.x} x2={sample.x} y1="0" y2="80" stroke="currentColor" stroke-dasharray="3" />
      {#if sample.y != null}<circle cx={sample.x} cy={sample.y} r="3" fill="currentColor" />{/if}
    </svg>
    <input type="range" aria-label={`${label} time`} min="0" max={points.length - 1} value={index}
      aria-valuetext={describe(sample)} oninput={e => select(e.currentTarget.valueAsNumber)} />
    <div class="dot-row" style="justify-content:space-between">
      <span>{formatTime(series.start)}</span><span>{formatTime(series.end)}</span>
    </div>
    <details bind:open={expanded}>
      <summary>Values ({points.length})</summary>
      {#if expanded}
        <ol>{#each series.samples as item (item.time)}<li>{describe(item)}</li>{/each}</ol>
      {/if}
    </details>
  {/if}
</figure>
