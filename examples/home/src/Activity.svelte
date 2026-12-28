<script>
  import { untrack } from 'svelte'
  import { Sparkline } from 'shell:charts'
  import { clock, history, stateText } from './home.js'
  let { server, items, now, enabled, select } = $props()
  let room = $state('')
  let hours = $state(6)
  let selected = $state('')
  let data = $state()
  let pending = $state(false)
  let error = $state(false)
  let request = $state(0)
  let rooms = $derived([...new Set(items.map(item => item.room))].sort())
  let source = $derived(items.filter(item => !room || item.room === room))
  let candidates = $derived(source.filter(item => item.domain !== 'camera' && item.group !== 'presence' && (!item.actions || item.history) &&
    (!selected || item.id === selected)))
  let timeline = $derived.by(() => {
    const rows = new Map()
    const lookup = new Map(source.map(item => [item.id, item]))
    const latest = source.map(item => ({ id: item.id, state: item.state, at: item.last_changed }))
    const visible = new Set(candidates.map(item => item.id))
    for (const point of [...latest, ...(data?.points ?? []).filter(point => visible.has(point.id))]) {
      const item = lookup.get(point.id)
      if (!item || selected && item.id !== selected || !(Date.parse(point.at) >= now - hours * 3600000)) continue
      rows.set(`${point.id}/${Date.parse(point.at)}`, { at: point.at, item, state: point.state, text: stateText({ ...item, state: point.state }) })
    }
    return [...rows.values()].sort((a, b) => Date.parse(b.at) - Date.parse(a.at))
  })
  let chart = $derived(selected && data ? timeline.map(row => ({
    time: Date.parse(row.at),
    value: row.state?.trim() && Number.isFinite(Number(row.state)) ? Number(row.state) : null,
  })).reverse() : [])

  $effect(() => {
    if (!enabled) { pending = false; error = false; request = 0; data = null; return }
    if (!request) { pending = false; error = false; return }
    const controller = new AbortController()
    data = null
    error = false
    pending = true
    const targets = untrack(() => candidates)
    if (!targets.length) { pending = false; return }
    history(server, targets, hours, controller.signal, enabled).then(value => {
      if (!controller.signal.aborted) data = value
    }).catch(() => {
      if (!controller.signal.aborted) error = true
    }).finally(() => { if (!controller.signal.aborted) pending = false })
    return () => controller.abort()
  })
</script>

<section class="panel">
  <h2>Activity</h2>
  <div class="actions">
    <label>Room <select bind:value={room} onchange={() => { selected = ''; request = 0; data = null }}>
      <option value="">All rooms</option>
      {#each rooms as value}<option>{value}</option>{/each}
    </select></label>
    <label>Device <select bind:value={selected} onchange={() => { request = 0; data = null }}>
      <option value="">All devices</option>
      {#each source as item}<option value={item.id}>{item.name}</option>{/each}
    </select></label>
    <label>Period <select bind:value={hours} onchange={() => { request = 0; data = null }}>
      {#each [1, 6, 24] as value}<option {value}>{value}h</option>{/each}
    </select></label>
    {#if enabled}
      <button disabled={pending || !candidates.length || (enabled === 'resource' && !selected)} onclick={() => ++request}>
        {enabled === 'resource' ? selected ? 'Read history' : 'Select one device for history' : `Read history · ${Math.min(10, candidates.length)} devices`}
      </button>
    {/if}
  </div>
  <p>Home Assistant · Latest change per device{data ? ' plus reported history' : ''}. Gaps are possible.</p>
  {#if pending}<p role="status">Request in progress…</p>{/if}
  {#if error}<p role="alert">History unavailable. Choose one device or check access.</p>{/if}
  {#if data?.partial}<p>Partial history. The request or the source omitted some observations.</p>{/if}
  {#if chart.filter(point => point.value != null).length > 1}
    <Sparkline label={timeline[0].item.name} points={chart} formatTime={clock}
      format={value => `${value} ${timeline[0].item.unit_of_measurement ?? ''}`} />
  {/if}
  {#each timeline.slice(0, 150) as row}
    <button class="row" onclick={() => select(row.item)}><span>{row.item.name}<small>{row.item.room} · {clock(row.at)}</small></span>
      <strong>{row.text}</strong></button>
  {:else}<p>No changes in the available sample.</p>{/each}
  {#if timeline.length > 150}<p>Latest 150 changes. Choose a shorter period for more detail.</p>{/if}
</section>
