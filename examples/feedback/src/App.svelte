<script>
  import { onMount } from 'svelte'
  import { mcp } from 'shell:bridge'
  import { config } from 'shell:config'
  import { preview } from './snapshot.js'

  const statuses = ['New', 'In review', 'Resolved', 'Archived']
  const storeId = config.stores?.submissions
  const controller = new AbortController()
  const { signal } = controller
  let items = $state.raw([])
  let query = $state('')
  let filter = $state('')
  let category = $state('')
  let selected = $state('')
  let busy = $state(true)
  let error = $state('')
  let notice = $state('')
  let status = $state('')
  let notes = $state('')
  let snapshot = $state('')
  let snapshotError = $state('')
  let retry = $state(0)
  let categories = $derived([...new Set(items.map(item => item.category))].sort())
  let results = $derived(items.filter(item =>
    (!filter || item.status === filter) && (!category || item.category === category) &&
    [item.artifactTitle, item.artifactId, item.title, item.message, item.url, item.route, item.notes]
      .join(' ').toLowerCase().includes(query.trim().toLowerCase())))
  let current = $derived(results.find(item => item.id === selected) ?? results[0])
  let dirty = $derived(current && (notes !== current.notes || status !== current.status))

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
      const index = new Map(reviews.map(row => [row.id, row]))
      items = reports.map(row => {
        const review = index.get(row.id)
        return { ...row, status: review?.status ?? 'New', notes: review?.notes ?? '', revision: review?.revision }
      }).sort((a, b) => b.timestamp.localeCompare(a.timestamp))
    } catch (e) {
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
    status = current?.status ?? ''
    notes = current?.notes ?? ''
  })

  $effect(() => {
    void retry
    snapshot = snapshotError = ''
    if (!current) return
    const { artifactId, snapshotKey } = current
    if (!snapshotKey.startsWith(`${artifactId}/`)) {
      snapshotError = 'Invalid snapshot key.'
      return
    }
    let active = true
    const key = { storeId: config.stores.snapshots, key: snapshotKey }
    call('read_object', { key }).then(({ data }) => {
      if (active) snapshot = preview(data)
    }).catch(e => {
      if (active) snapshotError = String(e)
    })
    return () => { active = false }
  })

  async function save() {
    if (!dirty || busy) return
    busy = true
    error = notice = ''
    const { id, artifactId, revision } = current
    const fieldsJson = JSON.stringify({ artifactId, status, notes })
    const put = { key: { collection: 'triage', id }, fieldsJson }
    if (revision) put.expectedRevision = revision
    try {
      await call('write_batch', { storeId, mutations: [{ put }] })
      await refresh()
      notice = 'Triage saved.'
    } catch (e) {
      error = `Could not save triage. ${e}`
    } finally {
      busy = false
    }
  }
</script>

<main>
  <header>
    <div><h1>Feedback inbox</h1><span>{items.filter(item => item.status === 'New').length} new · {items.length} total</span></div>
    <button onclick={refresh} disabled={busy || dirty}>{busy ? 'Please wait…' : 'Refresh'}</button>
  </header>
  <div class="filters">
    <input type="search" aria-label="Search feedback" placeholder="Search messages, pages or notes" bind:value={query} disabled={dirty || busy} />
    <select aria-label="Filter by status" bind:value={filter} disabled={dirty || busy}>
      <option value="">All statuses</option>
      {#each statuses as option}<option>{option}</option>{/each}
    </select>
    <select aria-label="Filter by category" bind:value={category} disabled={dirty || busy}>
      <option value="">All categories</option>
      {#each categories as option}<option>{option}</option>{/each}
    </select>
  </div>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if notice}<p role="status">{notice}</p>{/if}
  {#if current}
    <div class="layout">
      <nav aria-label="Feedback reports">
        {#each results as item (item.id)}
          <button aria-current={item === current} disabled={busy || dirty} onclick={() => { selected = item.id; notice = '' }}>
            <span class="line"><strong>{item.artifactTitle}</strong><small>{item.status}</small></span>
            <span class="excerpt">{item.message}</span>
            <span>{item.category} · {new Date(item.timestamp).toLocaleDateString()}</span>
          </button>
        {/each}
      </nav>
      <article>
        <span>{current.category} · {new Date(current.timestamp).toLocaleString()}</span>
        <h2>{current.title || current.artifactTitle}</h2>
        <p class="message">{current.message}</p>
        <dl>
          <dt>Artifact</dt><dd>{current.artifactTitle} · v{current.version} <span>{current.artifactId}</span></dd>
          <dt>Route</dt><dd>{current.route}</dd>
          <dt>Page</dt><dd>
            {#if safeURL(current.url)}
              <a href={safeURL(current.url)} target="_blank" rel="noopener noreferrer">{current.url}</a>
            {:else}{current.url}{/if}
          </dd>
          <dt>Viewport</dt><dd>{current.viewportWidth} × {current.viewportHeight} · Scroll {current.scrollX}, {current.scrollY}</dd>
        </dl>
        <section>
          <label>Status
            <select bind:value={status} disabled={busy} onchange={() => notice = ''}>
              {#each statuses as option}<option>{option}</option>{/each}
            </select>
          </label>
          <label>Notes<textarea rows="3" bind:value={notes} disabled={busy} oninput={() => notice = ''}></textarea></label>
          <div class="actions">
            {#if dirty}<button disabled={busy} onclick={() => { notes = current.notes; status = current.status }}>Discard changes</button>{/if}
            <button class="primary" disabled={!dirty || busy} onclick={save}>Save triage</button>
          </div>
        </section>
        <h3>Page snapshot</h3>
        {#if snapshotError}
          <p role="alert">{snapshotError}</p><button onclick={() => retry++}>Retry snapshot</button>
        {:else if snapshot}
          <iframe title="Page snapshot" sandbox="" referrerpolicy="no-referrer" srcdoc={snapshot}></iframe>
        {:else}<p>Snapshot in progress…</p>{/if}
      </article>
    </div>
  {:else if !busy && !error}
    <p class="empty">{items.length ? 'No reports match these filters.' : 'No feedback yet.'}</p>
  {/if}
</main>

<style>
  :global(body) { margin: 0; background: #f4f7f7 }
  main { max-width: 1280px; margin: auto; padding: clamp(14px, 3vw, 40px); color: #183039;
    font: 15px/1.5 system-ui; overflow-wrap: anywhere }
  header, .line, .actions { display: flex; align-items: center; gap: 10px; justify-content: space-between }
  h1, h2 { margin: 0; letter-spacing: -.03em }
  h1 { font-size: clamp(24px, 4vw, 34px) }
  span, dt { color: #51656b; font-size: 14px }
  strong, .excerpt { color: #183039 }
  button, select, input, textarea { padding: 10px 14px; border: 1px solid #c9d6d9; border-radius: 9px;
    font: inherit; color: inherit; background: white; min-width: 0 }
  button { font-weight: 600; cursor: pointer }
  button:disabled { cursor: default; opacity: .65 }
  button:hover:enabled { border-color: #057267 }
  .primary { color: white; background: #006b60; border-color: transparent }
  .filters { display: grid; grid-template-columns: 1fr auto auto; gap: 10px; margin: 22px 0 }
  .layout { display: grid; grid-template-columns: minmax(250px, 30%) minmax(0, 1fr); gap: 20px }
  nav { max-height: 80vh; overflow: auto; position: sticky; top: 12px; align-self: start }
  nav button { width: 100%; display: grid; text-align: left; gap: 8px; margin-bottom: 8px; font-weight: 400; padding: 16px }
  nav button[aria-current=true] { border-color: #057267; background: #e3f5f1 }
  small { border-radius: 20px; padding: 3px 9px; white-space: nowrap; background: #eff3f5; color: #18564f }
  .excerpt { display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden }
  article, .empty { background: white; border: 1px solid #d6e1e3; border-radius: 14px; padding: clamp(16px, 3vw, 32px) }
  .message { white-space: pre-wrap; font-size: 17px }
  dl { display: grid; grid-template-columns: auto 1fr; gap: 8px 18px; margin: 20px 0 }
  dd { margin: 0 }
  a, [role=status] { color: #006b60 }
  [role=alert] { color: #ab3020 }
  section { background: #f4f7f7; border-radius: 12px; padding: 16px; display: grid; gap: 12px }
  label { display: grid; gap: 5px; font-weight: 600 }
  textarea, select { font-weight: 400 }
  textarea { resize: vertical }
  .actions { justify-content: end; flex-wrap: wrap }
  iframe { width: 100%; box-sizing: border-box; border: 1px solid #ccd9db; height: 60vh; border-radius: 8px }
  @media (max-width: 760px) {
    .layout { grid-template-columns: minmax(0, 1fr) }
    nav { position: static; max-height: 30vh }
    .filters { grid-template-columns: 1fr 1fr }
    input { grid-column: 1 / -1 }
  }
</style>
