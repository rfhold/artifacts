<script>
  import { onMount } from 'svelte'
  import { config } from 'shell:config'
  import { conversations, message, sourceLink, timestamp } from './threads.js'

  let db
  let threads = $state.raw([])
  let loading = $state(true)
  let loadError = $state('')
  let saveError = $state('')
  let busy = $state(false)
  let artifact = $state('')
  let status = $state('All')
  let query = $state('')
  let selected = $state('')
  let name = $state('')
  let drafts = $state({})
  let artifacts = $derived([...new Map(threads.map(t => [t.artifactId, t.artifactTitle]))])
  let visible = $derived(threads.filter(t =>
    (!artifact || t.artifactId === artifact) &&
    (status === 'All' || (status === 'Resolved') === t.resolved) &&
    [t.title, t.artifactTitle, t.path, t.excerpt, ...t.messages.flatMap(m => [m.author, m.body])]
      .some(value => value.toLowerCase().includes(query.trim().toLowerCase()))))
  let current = $derived(visible.find(t => t.id === selected) ?? visible[0])

  onMount(() => {
    db = conversations({ storeId: config.stores?.conversations, alias: 'artifacts' }, rows => {
      threads = rows
      loading = false
      if (!selected && current) selected = current.id
    }, error => loadError = error)
    return () => db.destroy()
  })

  async function save(t, replying) {
    if (busy || (replying && !drafts[t.id]?.trim())) return
    busy = true
    saveError = ''
    try {
      const saved = await db.save(replying
        ? { ...t, messages: [...t.messages, message(name, drafts[t.id])], resolved: false }
        : { ...t, resolved: !t.resolved })
      threads = [saved, ...threads.filter(row => row.id !== saved.id)]
      if (replying) delete drafts[t.id]
    } catch (error) {
      saveError = `Could not save. Check for newer replies and retry. ${error}`
    } finally {
      busy = false
    }
  }
</script>

<main>
  <header>
    <div><small>Comments</small><h1>Conversation inbox</h1></div>
    <span>{threads.filter(t => !t.resolved).length} open · {threads.length} total</span>
  </header>
  <div class="filters">
    <input type="search" bind:value={query} aria-label="Search comments" placeholder="Search comments, names or pages" />
    <select aria-label="Artifact" bind:value={artifact}>
      <option value="">All artifacts</option>
      {#each artifacts as [id, title]}
        <option value={id}>{title}</option>
      {/each}
    </select>
    <select aria-label="Status" bind:value={status}>
      <option>All</option><option>Open</option><option>Resolved</option>
    </select>
  </div>
  {#if loadError || saveError}
    <p role="alert">{saveError || loadError} <button onclick={() => { saveError = ''; db.refresh() }}>Refresh</button></p>
  {/if}
  {#if current}
    <div class="layout">
      <nav aria-label="Conversations">
        {#each visible as t (t.id)}
          {@const last = t.messages.at(-1)}
          <button aria-current={current.id === t.id} onclick={() => selected = t.id}>
            <small>{t.artifactTitle} · {t.resolved ? 'Resolved' : 'Open'} · {t.messages.length}</small>
            <strong>{t.title}</strong>
            <span>{last.author}: {last.body}</span>
          </button>
        {/each}
      </nav>
      {#key current.id}
        {@const href = sourceLink(current)}
        <section aria-label="Conversation">
          <header>
            <div>
              <small>{current.artifactTitle} · {current.resolved ? 'Resolved' : 'Open'}</small>
              <h2>{current.title}</h2>
            </div>
            <button disabled={busy} onclick={() => save(current, false)}>{current.resolved ? 'Reopen' : 'Resolve'}</button>
          </header>
          {#if href}
            <a href={href} target="_blank" rel="noopener noreferrer">Open thread at {current.origin}{current.path}</a>
          {/if}
          <blockquote>{current.excerpt || 'No saved excerpt'}</blockquote>
          {#each current.messages as m}
            <article>
              <strong>{m.author}</strong>
              <time datetime={m.at}>{timestamp(m.at)}</time>
              <p>{m.body}</p>
            </article>
          {/each}
          <form onsubmit={event => { event.preventDefault(); save(current, true) }}>
            <input bind:value={name} maxlength="60" autocomplete="nickname" aria-label="Display name" placeholder="Display name (optional)" />
            <textarea rows="3" bind:value={drafts[current.id]} maxlength="4000" required
              aria-label="Reply" placeholder="Write a reply…" disabled={busy}></textarea>
            <button disabled={busy || !drafts[current.id]?.trim()}>{current.resolved ? 'Reply and reopen' : 'Reply'}</button>
          </form>
        </section>
      {/key}
    </div>
  {:else if !loadError}
    <section class="empty">{loading ? 'Loading conversations…' : threads.length ? 'No matching conversations.' : 'New comments will appear here.'}</section>
  {/if}
</main>

<style>
  :global(body) { margin: 0; background: #f2f6f5; color: #183431; font: 15px/1.5 system-ui, sans-serif }
  * { box-sizing: border-box }
  main { max-width: 1140px; margin: auto; padding: clamp(16px, 4vw, 52px); overflow-wrap: anywhere }
  header, .filters { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap }
  h1, h2 { letter-spacing: -.04em; line-height: 1.15; margin: 5px 0 }
  h1 { font-size: clamp(26px, 4vw, 38px) }
  small, a { color: #00685d; font-weight: 600 }
  span, time { color: #556768 }
  time { margin-left: 8px; font-size: 13px }
  .filters { margin: 26px 0 16px }
  .filters input { flex: 1 1 290px }
  button, input, textarea, select { max-width: 100%; min-width: 0; font: inherit; color: inherit; border: 1px solid #cedbd9; border-radius: 9px; padding: 10px 14px; background: white }
  button, select { cursor: pointer }
  button:hover { background: #edf6f4 }
  :focus-visible { outline: 3px solid #68c9bc; outline-offset: 2px }
  .layout { display: grid; grid-template-columns: minmax(220px, 32%) minmax(0, 1fr); gap: 18px; align-items: start }
  nav { display: grid; gap: 8px; max-height: 75vh; overflow: auto }
  nav button { display: grid; text-align: left; gap: 5px; padding: 16px; width: 100% }
  nav button[aria-current=true] { border-color: #00766a; background: #dff4ed }
  nav span { display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden }
  section { background: white; padding: clamp(16px, 3vw, 32px); border-radius: 14px; border: 1px solid #dae4e2 }
  .empty { text-align: center; padding: 60px 15px }
  blockquote { background: #f2f7f6; margin: 20px 0; padding: 12px 16px; border-left: 3px solid #69baa8 }
  article { padding: 14px 0; border-bottom: 1px solid #e3eceb }
  article p { margin: 6px 0; white-space: pre-wrap }
  form { display: grid; gap: 10px; margin-top: 18px }
  textarea { resize: vertical }
  form button { background: #006a62; color: white; justify-self: end }
  form button:hover { background: #004d47 }
  button:disabled { opacity: .55; cursor: default }
  [role=alert] { color: #952614 }
  @media (max-width: 690px) {
    .layout { grid-template-columns: 100% }
    nav { max-height: 29vh }
    select { flex: 1 }
  }
</style>
