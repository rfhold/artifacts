<script>
  import { dataOf, instant, measure, time, title } from './status.js'
  let { result, bundle, minutes, now, end, cursor, setCursor, pin } = $props()
  const colors = ['#96c7ff', '#ffb481', '#87e3ad', '#ecaeed', '#ffe082', '#80dbdc']
  let series = $derived((dataOf(result)?.series ?? []).filter(item => Array.isArray(item.points)))
  let last = $derived(instant(dataOf(result)?.end) ?? end ?? now)
  let first = $derived(instant(dataOf(result)?.start) ?? last - minutes * 60)
  let step = $derived(dataOf(result)?.step ?? (minutes <= 60 ? 60 : minutes <= 360 ? 120 : 480))
  let values = $derived(series.flatMap(item => item.points.map(([, value]) => value).filter(Number.isFinite)))
  let floor = $derived(values.length ? Math.min(0, ...values) : 0)
  let ceiling = $derived(values.length ? Math.max(floor + 0.0001, ...values) : 1)
  let shownCursor = $derived(cursor == null ? last : Math.max(first, Math.min(last, cursor)))
  let outside = $derived(cursor != null && (cursor < first || cursor > last))
  const x = timestamp => 10 + (timestamp - first) / Math.max(1, last - first) * 580
  const y = value => 100 - (value - floor) / (ceiling - floor) * 90

  function segments(points) {
    const lines = []
    let line = []
    let previous
    for (const [at, value] of points) {
      if (!Number.isFinite(at) || !Number.isFinite(value) || (previous != null && at - previous > step * 1.5)) {
        if (line.length) lines.push(line)
        line = []
      }
      if (Number.isFinite(at) && Number.isFinite(value)) line.push([x(at), y(value)])
      previous = at
    }
    if (line.length) lines.push(line)
    return lines
  }

  function sample(values) {
    if (outside) return null
    const value = values.reduce((best, point) => Math.abs(point[0] - shownCursor) < Math.abs((best?.[0] ?? Infinity) - shownCursor) ? point : best, null)
    return value && Math.abs(value[0] - shownCursor) <= step / 2 ? value[1] : null
  }
  function scrub(event) {
    if (!event.isPrimary) return
    if (event.type === 'pointerdown') event.currentTarget.setPointerCapture(event.pointerId)
    if (!event.currentTarget.hasPointerCapture(event.pointerId)) return
    const box = event.currentTarget.getBoundingClientRect()
    const position = ((event.clientX - box.left) / box.width * 600 - 10) / 580
    setCursor(Math.round(first + Math.max(0, Math.min(1, position)) * (last - first)))
  }
</script>

<section class="ce-chart" aria-label={`${title(bundle)} history`}>
  <h3>{title(bundle)} history</h3>
  {#if values.length}
    <svg viewBox="0 0 600 110" preserveAspectRatio="none" role="img" onpointerdown={scrub} onpointermove={scrub}
      aria-label={`${title(bundle)} chart. ${series.length} series, ${time(first)} to ${time(last)}.`}>
      <path d="M10 10H590 M10 55H590 M10 100H590" fill="none" stroke="#32465f" />
      {#each series as item, index}
        {#each segments(item.points) as line}
          {#if line.length === 1}
            <circle cx={line[0][0]} cy={line[0][1]} r="2.5" fill={colors[index % colors.length]} />
          {:else}
            <polyline points={line.map(pair => pair.join(',')).join(' ')} fill="none" stroke={colors[index % colors.length]} stroke-width="2" vector-effect="non-scaling-stroke" />
          {/if}
        {/each}
      {/each}
      {#if cursor != null && cursor >= first && cursor <= last}
        <line x1={x(cursor)} x2={x(cursor)} y1="5" y2="103" stroke="white" stroke-dasharray="4 3" />
      {/if}
    </svg>
    <div class="ce-chart-axis"><small>{time(first)}</small><small>{time(last)}</small></div>
    {#if outside}<p class="ce-fresh">The selected cursor lies outside this chart.</p>{/if}
    <label>Chart cursor · {time(shownCursor)}
      <input type="range" min={first} max={last} step="1" value={shownCursor}
        aria-valuetext={time(shownCursor)} oninput={event => setCursor(Number(event.currentTarget.value))} />
    </label>
    <button type="button" onclick={() => pin(shownCursor)}>Pin cursor time</button>
    <ul class="ce-chart-summary">
      {#each series as item, index}
        <li style:--series-color={colors[index % colors.length]}>
          <strong>{Object.values(item.labels ?? {}).join(' / ') || title(bundle)}</strong>
          <span>{measure(sample(item.points), item.unit)} at cursor</span>
        </li>
      {/each}
    </ul>
    {#if dataOf(result)?.coverage?.has_gaps}<p class="ce-fresh">This range contains gaps in source samples.</p>{/if}
    {#if dataOf(result)?.pod_identity === 'name_only'}<p class="ce-fresh">These metrics match Pod names, not UIDs. A name can refer to different Pods over time.</p>{/if}
  {:else}
    <p class="ce-fresh">{result ? 'No samples in the selected time range.' : 'Read series…'}</p>
  {/if}
</section>
