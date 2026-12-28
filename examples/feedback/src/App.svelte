<script>
  import { onMount, tick } from 'svelte'
  import { mcp } from 'shell:bridge'
  import { config } from 'shell:config'
  import { navigation } from 'shell:navigation'
  import { preview } from './snapshot.js'
  import { attachmentKey, matches, triagePut, unpack } from './triage.js'

  const statuses = ['New', 'In review', 'Resolved', 'Archived']
  const storeId = config.stores?.submissions
  const controller = new AbortController()
  const { signal } = controller
  const fields = ({ status, notes, assignee, fix, pins }) => ({ status, notes, assignee, fix, pins })
  const percent = value => Math.round(value * 100)
  let items = $state.raw([])
  let query = $state('')
  let filter = $state('')
  let category = $state('')
  let selected = $state('')
  let busy = $state(true)
  let error = $state('')
  let notice = $state('')
  let edit = $state()
  let undo = $state.raw()
  let snapshot = $state('')
  let snapshotError = $state('')
  let retry = $state(0)
  let zoom = $state(100)
  let available = $state(0)
  let annotate = $state(false)
  let queue = $state()
  let touch
  let categories = $derived([...new Set(items.map(item => item.category))].sort())
  let results = $derived(items.filter(item => matches(item, query, category, filter)))
  let current = $derived(results.find(item => item.id === selected) ?? results[0])
  let index = $derived(results.indexOf(current))
  let dirty = $derived(current && edit && JSON.stringify(edit) !== JSON.stringify(fields(current)))
  let locked = $derived(busy || dirty)
  let width = $derived(Math.min(8192, Math.max(1, current?.viewportWidth || 1280)))
  let height = $derived(Math.min(8192, Math.max(1, current?.viewportHeight || 720)))
  let scale = $derived(Math.min(1, available / width) * zoom / 100)
  $effect(() => navigation.setDirty(!!dirty))

  function safeURL(value) {
    try {
      const url = new URL(value)
      if (['http:', 'https:'].includes(url.protocol) && !url.username && !url.password) return url.href
    } catch {}
  }

  async function call(name, args) {
    const result = await mcp.server('artifacts').callTool({ name, arguments: args }, { signal })
    if (result.isError) throw Error(result.content?.[0]?.text || `${name} failed`)
    return result.structuredContent
  }

  async function list(collection) {
    const rows = []
    let cursor = ''
    do {
      const page = await call('find_records', { storeId, collection, cursor })
      for (const row of page.records) {
        rows.push({ ...JSON.parse(row.fieldsJson), id: row.key.id, revision: row.revision })
      }
      cursor = page.nextCursor
    } while (cursor)
    return rows
  }

  async function refresh() {
    busy = true
    error = notice = ''
    try {
      if (!storeId || !config.stores?.snapshots) throw Error('Configure both feedback stores.')
      await mcp.ready()
      const [reports, reviews] = await Promise.all([list('feedback'), list('triage')])
      const reviewsById = new Map(reviews.map(row => [row.id, row]))
      items = reports.map(row => {
        const review = reviewsById.get(row.id)
        return { ...row, status: review?.status ?? 'New', ...unpack(review?.notes), revision: review?.revision }
      }).sort((a, b) => b.timestamp.localeCompare(a.timestamp))
      if (undo && !items.some(item => item.id === undo.id && item.revision === undo.revision)) undo = undefined
    } catch (e) {
      items = []
      undo = undefined
      error = String(e)
    } finally {
      busy = false
    }
  }

  onMount(() => {
    refresh()
    return () => controller.abort()
  })

  $effect(() => {
    edit = current && structuredClone(fields(current))
    annotate = false
    tick().then(() => queue?.querySelector('[aria-current=true]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' }))
  })

  $effect(() => {
    void retry
    snapshot = snapshotError = ''
    if (!current) return
    let active = true
    async function load() {
      try {
        const key = attachmentKey(current, config.stores.snapshots)
        const { data } = await call('read_object', { key })
        if (!data) throw Error('Empty snapshot.')
        if (active) snapshot = preview(data)
      } catch (e) {
        if (active) snapshotError = String(e)
      }
    }
    load()
    return () => { active = false }
  })

  function move(offset) {
    if (locked || !results[index + offset]) return
    selected = results[index + offset].id
    notice = error = ''
  }

  function shortcuts(event) {
    if (event.defaultPrevented || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey ||
        event.target.closest('input,textarea,select,[contenteditable]')) return
    if (event.key === 'j') move(1)
    if (event.key === 'k') move(-1)
  }

  function swipe(event) {
    if (!touch || event.changedTouches.length !== 1) return
    const end = event.changedTouches[0]
    const dx = end.clientX - touch.clientX
    if (Math.abs(dx) > 64 && Math.abs(dx) > 2 * Math.abs(end.clientY - touch.clientY)) move(dx < 0 ? 1 : -1)
    touch = undefined
  }

  function pin(event) {
    if (!annotate || busy) return
    const bounds = event.currentTarget.getBoundingClientRect()
    const x = event.detail ? (event.clientX - bounds.left) / bounds.width : .5
    const y = event.detail ? (event.clientY - bounds.top) / bounds.height : .5
    const clamp = n => Math.max(0, Math.min(1, n))
    edit.pins.push({ x: clamp(x), y: clamp(y), label: '' })
  }

  async function save(restore = false) {
    if (!current || busy || (restore ? !undo || dirty || undo.id !== current.id || undo.revision !== current.revision : !dirty)) return
    busy = true
    error = notice = ''
    const put = triagePut(current, restore ? undo.previous : edit, restore)
    try {
      const { written } = await call('write_batch', { storeId, mutations: [{ put }] })
      const revision = written?.[0]?.revision
      undo = !restore && revision ? { id: current.id, previous: fields(current), revision } : undefined
      selected = current.id
      await refresh()
      if (!error) notice = restore ? 'Previous triage restored.' : 'Triage saved.'
    } catch (e) {
      undo = undefined
      error = `Could not confirm triage. Your edits are here. Copy them before discarding and refreshing. ${e}`
    } finally {
      busy = false
    }
  }
</script>

<svelte:window onkeydown={shortcuts} onbeforeunload={event => {
  if (dirty) { event.preventDefault(); event.returnValue = true }
}} />

<main data-feedback-private>
  <header>
    <h1>Feedback inbox</h1>
    <button onclick={refresh} disabled={locked}>{busy ? 'Please wait…' : 'Refresh'}</button>
  </header>
  <div class="bar">
    {#each ['', ...statuses] as option}
      <button aria-pressed={filter === option} disabled={locked} onclick={() => filter = option}>
        {option || 'All'} · {items.filter(item => !option || item.status === option).length}
      </button>
    {/each}
    <input type="search" aria-label="Search feedback" placeholder="Search reports, people or notes" bind:value={query} disabled={locked} />
    <select aria-label="Filter by category" bind:value={category} disabled={locked}>
      <option value="">All categories</option>
      {#each categories as option}<option>{option}</option>{/each}
    </select>
  </div>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if notice}<p role="status">{notice}</p>{/if}
  {#if current && edit}
    <div class="layout">
      <nav aria-label="Feedback reports" bind:this={queue}>
        {#each results as item (item.id)}
          <button aria-current={item === current} disabled={locked} onclick={() => { selected = item.id; notice = error = '' }}>
            <strong>{item.artifactTitle} · v{item.version}</strong>
            <span class="excerpt">{item.message}</span>
            <small>{item.category} · {item.status} · {new Date(item.timestamp).toLocaleDateString()}</small>
            {#if item.assignee}<small>{item.assignee}</small>{/if}
          </button>
        {/each}
      </nav>
      <article>
        <div class="bar">
          <button aria-keyshortcuts="k" disabled={locked || !index} onclick={() => move(-1)}>Previous · K</button>
          <small aria-live="polite">{index + 1} / {results.length}</small>
          <button aria-keyshortcuts="j" disabled={locked || index === results.length - 1} onclick={() => move(1)}>Next · J</button>
        </div>
        <div class="detail">
          <section class="capture" aria-label="Page snapshot">
            {#if snapshotError}
              <p role="alert">{snapshotError}</p><button onclick={() => retry++}>Retry snapshot</button>
            {:else if snapshot}
              <div class="bar">
                <button aria-label="Fit snapshot" onclick={() => zoom = 100}>Fit</button>
                <input type="range" aria-label="Zoom snapshot" min="50" max="400" step="10" bind:value={zoom} />
                <small>{zoom}%</small>
                <button aria-pressed={annotate} onclick={() => annotate = !annotate}>{annotate ? 'Browse' : 'Annotate'}</button>
              </div>
              {#if annotate}<small>Tap the original viewport to pin. Enter adds a pin at the center.</small>{/if}
              <div class="stage" bind:clientWidth={available}>
                <div class="frame" style:width={`${width * scale}px`} style:height={`${height * scale}px`}>
                  {#key annotate}
                    <iframe title="Page snapshot" sandbox="" referrerpolicy="no-referrer" srcdoc={snapshot}
                      inert={annotate} {width} {height} style:transform={`scale(${scale})`}></iframe>
                  {/key}
                  {#if annotate}
                    <button class="overlay" aria-label="Place annotation" disabled={busy} onclick={pin}>
                      {#each edit.pins as point, i}
                        <b style:left={`${point.x * 100}%`} style:top={`${point.y * 100}%`}>{i + 1}</b>
                      {/each}
                    </button>
                  {/if}
                </div>
              </div>
            {:else}<p>Loading snapshot…</p>{/if}
            {#each edit.pins as point, i}
              <div class="bar">
                <label>Pin {i + 1} · {percent(point.x)}%, {percent(point.y)}%
                  <input disabled={busy} bind:value={point.label} placeholder="Describe this area" />
                </label>
                <button disabled={busy} aria-label={`Remove pin ${i + 1}`} onclick={() => edit.pins.splice(i, 1)}>Remove</button>
              </div>
              {#if annotate}
                <div class="bar">
                  {#each ['x','y'] as axis}
                    <label>{axis.toUpperCase()}<input disabled={busy} type="range" min="0" max="1" step=".01" bind:value={point[axis]} /></label>
                  {/each}
                </div>
              {/if}
            {/each}
          </section>
          <section>
            <div role="group" aria-label="Report details" class="description" ontouchstart={e => touch = e.touches.length === 1 ? e.touches[0] : undefined} ontouchend={swipe}>
              <small>{current.category} · {new Date(current.timestamp).toLocaleString()}</small>
              <h2>{current.title || current.artifactTitle}</h2>
              <p>{current.message}</p>
              <strong>{current.artifactTitle} · v{current.version}</strong>
              <details><summary>Page details</summary>
                <dl>
                  <dt>Artifact</dt><dd>{current.artifactId}</dd>
                  <dt>Route</dt><dd>{current.route}</dd>
                  <dt>Page</dt><dd>
                    {#if safeURL(current.url)}
                      <a href={safeURL(current.url)} target="_blank" rel="noopener noreferrer">{current.url}</a>
                    {:else}{current.url}{/if}
                  </dd>
                  <dt>Viewport</dt><dd>{current.viewportWidth} × {current.viewportHeight} · Scroll {current.scrollX}, {current.scrollY}</dd>
                </dl>
              </details>
            </div>
            <div class="bar">
              <label>Status<select bind:value={edit.status} disabled={busy}>
                {#each statuses as option}<option>{option}</option>{/each}
              </select></label>
              <label>Assign to<input placeholder="Unassigned" disabled={busy} bind:value={edit.assignee} /></label>
            </div>
            <label>Notes<textarea rows="3" bind:value={edit.notes} disabled={busy}></textarea></label>
            <label>Fixed in version<input disabled={busy} bind:value={edit.fix} placeholder="Optional" /></label>
            <div class="bar">
              <button class="primary" disabled={busy || !dirty} onclick={() => save()}>Save triage</button>
              {#if dirty}<button disabled={busy} onclick={() => edit = structuredClone(fields(current))}>Discard changes</button>
              {:else if undo?.id === current.id && undo.revision === current.revision}
                <button disabled={busy} onclick={() => save(true)}>Undo triage</button>
              {/if}
            </div>
            <details>
              <summary>History · {current.history.length}</summary>
              {#each [...current.history].reverse() as entry}
                <p><small>{new Date(entry.time).toLocaleString()}</small><br />
                  {entry.undo ? 'Undo · ' : ''}{entry.status} · {entry.assignee || 'Unassigned'}
                  {entry.fix ? ` · Fixed in ${entry.fix}` : ''}</p>
              {/each}
            </details>
          </section>
        </div>
      </article>
    </div>
  {:else if !busy && !error}
    <p>{items.length ? 'No reports match these filters.' : 'No feedback yet.'}</p>
  {/if}
</main>

<style>
  main { position:fixed; inset:0; overflow:auto; background:#000; color:#f1f3f7; color-scheme:dark; accent-color:#faf5eb; font:.94rem/1.55 'Noto Sans',system-ui,sans-serif; padding:clamp(12px,2.5vw,36px); overflow-wrap:anywhere }
  * { min-width:0; box-sizing:border-box }
  header, .bar { display:flex; flex-wrap:wrap; align-items:center; gap:8px; margin-bottom:14px }
  h1 { flex:1; display:flex; align-items:center; gap:16px; font:clamp(1.6em,4vw,2em)/1.25 Dots,system-ui; margin:0; color:#faf5eb }
  h1::after { content:''; flex:1; min-width:12px; height:5px; background:radial-gradient(circle,#777 1px,transparent 1.3px) 0 center/6px 5px }
  h2 { font-size:1.25em; line-height:1.25; margin:8px 0 }
  small, dt { color:#aeb3bf; font:.79rem/1.5 'Noto Sans Mono',monospace }
  button, select, input, textarea { font:inherit; color:inherit; background:#111114; padding:7px 12px; min-height:38px; max-width:100%; border:1px solid #ffffff32; border-radius:10px }
  label { display:grid; flex:1 1 8rem; gap:5px; color:#c4c7cd; margin:8px 0 }
  textarea { resize:vertical }
  input { flex:1 1 9rem }
  button, summary { cursor:pointer }
  button:disabled { opacity:.56; cursor:default }
  button:hover:enabled, button[aria-pressed=true], nav button[aria-current=true] { border-color:#b3c7e6; background:#17181b }
  button.primary { color:#000; background:#faf5eb; font-weight:600 }
  :focus-visible { outline:2px solid #faf5eb; outline-offset:2px }
  .layout { display:grid; grid-template-columns:clamp(14rem,20vw,19rem) 1fr; gap:16px }
  nav { max-height:80dvh; overflow:auto; position:sticky; top:0; align-self:start; padding:4px; scroll-snap-type:y proximity }
  nav button { width:100%; display:grid; gap:6px; text-align:left; background:#09090b; padding:14px; margin-bottom:8px; scroll-snap-align:start }
  .excerpt { display:-webkit-box; -webkit-line-clamp:2; -webkit-box-orient:vertical; overflow:hidden; color:#c4c7cd }
  .detail { display:grid; grid-template-columns:1fr minmax(18rem,32%); align-items:start; gap:12px }
  section { padding:14px; background:#09090b; border:1px solid #ffffff21; border-radius:16px }
  .stage { overflow:auto; max-height:65dvh; margin:12px 0; border-radius:10px; background:radial-gradient(#303036 1px,transparent 1px) 0 0/12px 12px }
  .frame { position:relative; margin:auto; overflow:hidden; background:white }
  iframe { position:absolute; inset:0; border:0; transform-origin:top left; color-scheme:normal }
  .overlay, .overlay:hover:enabled { position:absolute; inset:0; width:100%; height:100%; padding:0; border:none; cursor:crosshair; background:transparent; outline-offset:-4px }
  b { position:absolute; transform:translate(-50%,-50%); background:#ff7a69; color:#000; border:2px solid #000; width:28px; height:28px; border-radius:50%; pointer-events:none }
  .description { touch-action:pan-y pinch-zoom }
  .description p { white-space:pre-wrap }
  summary { padding:10px 0; color:#b3c7e6 }
  dl { display:grid; grid-template-columns:auto 1fr; gap:6px }
  dd { margin:0 }
  a, [role=status] { color:#b3c7e6 }
  [role=alert] { color:#ff7a69 }
  @media (max-width:67rem) { .detail { grid-template-columns:1fr } }
  @media (max-width:46rem) {
    .layout { grid-template-columns:1fr }
    nav { position:static; display:flex; gap:8px; scroll-snap-type:x mandatory }
    nav button { flex:0 0 86%; margin:0 }
    .stage { max-height:38dvh }
  }
  @media (pointer:coarse) { button, input, summary, select { min-height:44px } }
  @media (prefers-reduced-motion:no-preference) { button { transition:border-color .15s } }
  @media (forced-colors:active) { [aria-current=true], [aria-pressed=true] { outline:2px solid Highlight } }
</style>
