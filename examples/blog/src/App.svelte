<script>
  import { onMount } from 'svelte'
  import { mcp } from 'shell:bridge'
  import { config } from 'shell:config'
  import { navigation } from 'shell:navigation'
  import { createFeedback } from 'artifact:feedback'
  import { discussion } from './discussion.js'
  import { cover, monthDays, mutation, postPath, releaseInstant, selectedPost } from './publication.js'

  const feedback = createFeedback({ binding: 'feedback' })
  let comments = $state.raw()
  const controller = new AbortController()
  const { signal } = controller
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone
  const monthFormat = new Intl.DateTimeFormat(undefined, { month: 'long', year: 'numeric', timeZone: 'UTC' })
  const words = text => text.trim() ? text.trim().split(/\s+/).length : 0
  let storeId
  let generation = 0
  let author = $state(false)
  let posts = $state.raw([])
  let selected = $state(selectedPost(navigation.current()))
  let current = $derived(posts.find(p => p.id === selected))
  let query = $state('')
  let results = $derived(posts.filter(p => `${p.title}\n${p.body}`.toLowerCase().includes(query.trim().toLowerCase())))
  let drafts = $state([])
  let active = $state('')
  let draft = $derived(drafts.find(p => p.id === active))
  let published = $derived(posts.find(p => p.id === active))
  let conflict = $derived(draft && draft.revision !== published?.revision)
  let confirm = $state('')
  let preview = $state(true)
  let calendar = $state(false)
  let dragged = $state('')
  let month = $state(new Date())
  let days = $derived(monthDays(month.getUTCFullYear(), month.getUTCMonth()))
  let instant = $derived(draft && releaseInstant(draft.date, draft.utc))
  let busy = $state(true)
  let status = $state('Connecting')
  let error = $state('')

  $effect(() => navigation.setDirty(drafts.length > 0))

  async function call(name, args) {
    if (!author && name !== 'find_records') throw Error('Read only')
    const result = await mcp.server(author ? 'artifacts' : 'reader').callTool({ name, arguments: args }, { signal })
    if (result.isError) throw Error(result.content?.[0]?.text || `${name} failed`)
    return result.structuredContent
  }

  async function list(name, field, args) {
    const rows = []
    let cursor = ''
    do {
      const page = await call(name, { ...args, cursor })
      rows.push(...page[field])
      cursor = page.nextCursor
    } while (cursor)
    return rows
  }

  async function refresh() {
    const id = ++generation
    const rows = await list('find_records', 'records', { storeId, collection: 'posts' })
    if (generation === id) {
      posts = rows.map(r => ({ ...JSON.parse(r.fieldsJson), id: r.key.id, revision: r.revision }))
        .sort((a, b) => a.title.localeCompare(b.title))
    }
  }

  async function connect() {
    try {
      await mcp.ready()
      if (signal.aborted) return
      author = mcp.servers().includes('artifacts')
      if (author) comments = discussion()
      storeId = config.storeId
      if (!storeId && author) {
        const stores = await list('list_stores', 'stores', {})
        const storeName = config.storeName ?? 'Example Blog'
        const [store, duplicate] = stores.filter(s => s.spec.name === storeName)
        if (duplicate) throw Error(`More than one store has the name ${storeName}.`)
        storeId = store?.id
      }
      if (!storeId) throw Error('Configure the publication store ID.')
      await refresh()
      busy = false
      status = author ? 'Connected' : 'Read only'
      if (!author) return
      const notifications = { resourceSubscriptions: [`artifacts://stores/${storeId}/collections/posts`] }
      for await (const message of mcp.server('artifacts').listen({ notifications }, { signal })) {
        status = 'Live'
        await refresh()
      }
      status = 'Disconnected'
    } catch (e) {
      if (!signal.aborted) {
        error = String(e)
        status = 'Disconnected'
      }
    }
  }

  onMount(() => {
    const unsubscribe = navigation.subscribe(route => {
      selected = selectedPost(route)
      if (!busy) closeEditor()
    })
    connect()
    return () => {
      unsubscribe()
      controller.abort()
      comments?.destroy()
      feedback.destroy()
    }
  })

  function discuss(node, { id, title }) {
    if (author) return comments?.attach(node, { resource: { id, title, path: postPath(id) } })
  }

  function closeEditor() {
    active = confirm = ''
    calendar = false
  }

  function follow(event, route) {
    if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey || event.button) return
    event.preventDefault()
    navigation.push(route)
  }

  function start(post) {
    if (!author || busy) return
    error = confirm = ''
    active = post?.id ?? Array.from(crypto.getRandomValues(new Uint8Array(12)), n => (n & 31).toString(32)).join('')
    if (!drafts.some(p => p.id === active)) {
      drafts.push({ title: '', body: '', date: '', utc: false, ...post, id: active })
    }
    calendar = false
  }

  function discard() {
    drafts = drafts.filter(p => p.id !== active)
    closeEditor()
  }

  function reconcile() {
    if (busy || !draft || !conflict) return
    draft.revision = published?.revision
    draft.date = ''
    error = confirm = ''
  }

  function setDate(date, id = active) {
    const target = drafts.find(p => p.id === id)
    if (!target || busy) return
    active = id
    target.date = `${date}T${target.date.slice(11) || '09:00'}`
    dragged = confirm = ''
  }

  async function save() {
    if (!author || busy || !draft || conflict || !['Delete', 'Publish'].includes(confirm)) return
    const remove = confirm === 'Delete'
    const id = draft.id
    busy = true
    error = ''
    try {
      await call('write_batch', { storeId, mutations: [mutation(draft, remove)] })
      discard()
      navigation.push(remove ? '/' : postPath(id))
    } catch (e) {
      error = `Could not confirm the change. Check the published version before retrying. ${e}`
      confirm = ''
    } finally {
      await refresh().catch(e => error += ` ${e}`)
      busy = false
    }
  }
</script>

<svelte:window onbeforeunload={event => {
  if (drafts.length) { event.preventDefault(); event.returnValue = true }
}} />

{#snippet jacket(post)}
  {@const art = cover(post.id)}
  <span aria-hidden="true" class="cover" style:--angle={`${art.angle}deg`} style:--hue={art.hue} style:--x={`${art.x}%`}>
    {post.title.trim().slice(0, 1).toUpperCase() || '·'}
  </span>
{/snippet}

<main>
  <header>
    <h1>Field notes</h1>
    <small>{status}</small>
    {#if status === 'Disconnected'}<button disabled={!!drafts.length} onclick={() => location.reload()}>Reconnect</button>{/if}
    {#if author}
      <button onclick={() => feedback.open()}>Feedback</button>
      {#if comments}<button disabled={!!draft} onclick={() => comments.openPanel(current ? { resourceId: current.id } : {})}>Comments</button>{/if}
      <button class="primary" disabled={busy || !!draft} onclick={() => start()}>New post</button>
    {/if}
  </header>
  {#if error}<p role="alert" data-feedback-private>{error}</p>{/if}
  {#if author && drafts.length}
    <section data-feedback-private aria-label="Drafts">
      <footer><strong>Drafts · {drafts.length}</strong><small>Only in this tab. Closing or reloading discards drafts and release plans.</small></footer>
      <div class="shelf">
        {#each drafts as item (item.id)}
          <button disabled={busy || !!confirm} aria-current={active === item.id} draggable="true"
            ondragstart={() => dragged = item.id} ondragend={() => dragged = ''} onclick={() => start(item)}>
            {@render jacket(item)}
            <span>{item.title || 'Untitled'}<small>{item.date ? `${item.date.replace('T', ' ')} ${item.utc ? 'UTC' : zone}` : 'No release date'}</small></span>
          </button>
        {/each}
      </div>
    </section>
  {/if}
  {#if author && draft}
    <section data-feedback-private aria-label="Studio">
      <footer>
        <button disabled={busy} onclick={closeEditor}>Keep draft</button>
        <button aria-pressed={preview} onclick={() => preview = !preview}>{preview ? 'Focus' : 'Reader preview'}</button>
        <button aria-expanded={calendar} onclick={() => calendar = !calendar}>Plan release</button>
        <small>{words(draft.body)} words · {draft.revision ? `Revision ${draft.revision}` : 'New post'}</small>
      </footer>
      {#if calendar}
        <div class="layout plan" inert={busy || !!confirm}>
          <div>
            <footer>
              <button aria-label="Previous month" onclick={() => month = new Date(Date.UTC(month.getUTCFullYear(), month.getUTCMonth() - 1, 1))}>‹</button>
              <strong>{monthFormat.format(month)}</strong>
              <button aria-label="Next month" onclick={() => month = new Date(Date.UTC(month.getUTCFullYear(), month.getUTCMonth() + 1, 1))}>›</button>
            </footer>
            <div class="calendar">
              {#each ['Su','Mo','Tu','We','Th','Fr','Sa'] as day}<small>{day}</small>{/each}
              {#each days as day}
                <button style:grid-column={day.column} aria-label={day.date} aria-pressed={draft.date.startsWith(day.date)}
                  ondragover={e => { if (dragged) e.preventDefault() }}
                  ondrop={e => { e.preventDefault(); setDate(day.date, dragged) }}
                  onclick={() => setDate(day.date)}>{Number(day.date.slice(-2))}</button>
              {/each}
            </div>
          </div>
          <div>
            <label>Release time<input type="datetime-local" bind:value={draft.date} /></label>
            <label>Time zone<select bind:value={draft.utc}><option value={false}>{zone} (local)</option><option value={true}>UTC</option></select></label>
            {#if instant}<p role="status">{instant}</p>
            {:else if draft.date}<p role="alert">This time does not exist. Choose another time.</p>{/if}
            <p>Drop a draft on a date or choose a day. This plan lasts for this session. You must publish manually.</p>
            <button onclick={() => draft.date = ''}>Clear date</button>
          </div>
        </div>
      {/if}
      <div class:layout={preview || conflict}>
        <div class="editor" inert={busy || !!confirm}>
          <label>Title<input bind:value={draft.title} placeholder="Untitled" /></label>
          <label>Body<textarea rows="14" bind:value={draft.body} placeholder="Write your post…"></textarea></label>
        </div>
        {#if conflict}
          <article><p role="alert">The published version changed. Compare your draft with the current post before publishing again.</p>
            {#if published}<small>Published · Revision {published.revision}</small><h2>{published.title}</h2><p>{published.body}</p>{:else}<p>Post no longer available.</p>{/if}
            <button disabled={busy || !!confirm} onclick={reconcile}>{published ? 'Keep edits against this revision' : 'Keep as unpublished draft'}</button>
            <small>This clears your release date. Publishing still requires confirmation.</small>
          </article>
        {:else if preview}
          <article><small>Reader preview</small><h2>{draft.title.trim() || 'Untitled'}</h2><p>{draft.body}</p></article>
        {/if}
      </div>
      <footer class="sticky">
        {#if confirm}
          <strong>{confirm} {draft.title || 'untitled draft'}{confirm === 'Publish' ? ' publicly now' : ''}?</strong>
          <button disabled={busy} onclick={() => confirm = ''}>Cancel</button>
          <button class="primary" disabled={busy || (conflict && confirm !== 'Discard')} onclick={() => confirm === 'Discard' ? discard() : save()}>Confirm {confirm.toLowerCase()}</button>
        {:else}
          <button class="primary" disabled={busy || conflict || !draft.title.trim() || !draft.body.trim()} onclick={() => confirm = 'Publish'}>Publish now</button>
          <button disabled={busy} onclick={() => confirm = 'Discard'}>Discard draft</button>
          {#if draft.revision}<button class="danger" disabled={busy || conflict} onclick={() => confirm = 'Delete'}>Delete post</button>{/if}
        {/if}
      </footer>
    </section>
  {:else if selected}
    <footer>
      <a href={navigation.href('/')} onclick={event => follow(event, '/')}>All posts</a>
      {#if current}
        <small>{words(current.body)} words</small>
        {#if author}<button disabled={busy} onclick={() => start(current)}>Edit post</button>{/if}
      {/if}
    </footer>
    {#if current}
      {#key `${current.id}:${current.revision}`}
        <article use:discuss={current}>
          {@render jacket(current)}
          <h2 data-comment-id={`${current.id}:title`}>{current.title}</h2>
          <p data-comment-id={current.id}>{current.body}</p>
        </article>
      {/key}
    {:else if !busy}<p>Post unavailable.</p>{/if}
  {:else}
    <footer><strong>Published · {results.length}</strong>
      <input type="search" aria-label="Search published posts" placeholder="Search published posts" bind:value={query} />
    </footer>
    <nav aria-label="Published posts">
      {#each results as post (post.id)}
        <a href={navigation.href(postPath(post.id))} onclick={event => follow(event, postPath(post.id))}>
          {@render jacket(post)}
          <small>{words(post.body)} words</small>
          <strong>{post.title}</strong>
          <span class="excerpt">{post.body}</span>
        </a>
      {:else}
        {#if !busy}<p>{posts.length ? 'No matches.' : 'No posts yet.'}</p>{/if}
      {/each}
    </nav>
  {/if}
</main>

<style>
  main { position:fixed; inset:0; overflow:auto; background:#000; color:#f1f3f7; color-scheme:dark; font:.94rem/1.55 'Noto Sans',system-ui,sans-serif; padding:clamp(14px,3vw,48px) max(14px,calc((100vw - 74rem) / 2)); overflow-wrap:anywhere }
  * { box-sizing:border-box; min-width:0 }
  header, footer { display:flex; gap:10px; align-items:center; flex-wrap:wrap; margin-bottom:18px }
  header { padding-bottom:18px; border-bottom:1px solid #ffffff21 }
  h1 { flex:1; display:flex; align-items:center; gap:16px; font:clamp(1.75em,4vw,2.3em)/1.25 Dots,system-ui; margin:0; color:#faf5eb }
  h1::after { content:''; flex:1; min-width:12px; height:5px; background:radial-gradient(circle,#777 1px,transparent 1.3px) 0 center/6px 5px }
  small { display:block; color:#aeb3bf; font:.8rem/1.5 'Noto Sans Mono',monospace }
  footer strong { margin-right:auto }
  button, input, textarea, select, footer a { font:inherit; min-height:38px; border:1px solid #ffffff32; background:#111114; color:inherit; border-radius:10px; cursor:pointer; padding:7px 13px; max-width:100% }
  button:hover:enabled, a:hover, [aria-current=true], [aria-pressed=true] { border-color:#b3c7e6; background:#17181b }
  button.primary { background:#faf5eb; color:#000; font-weight:600 }
  button:disabled { cursor:default; opacity:.55 }
  :focus-visible { outline:2px solid #faf5eb; outline-offset:2px }
  a { color:#b3c7e6; text-decoration:none }
  .danger, [role=alert] { color:#ff7a69 }
  [role=status] { color:#b3c7e6 }
  nav { display:grid; grid-template-columns:repeat(auto-fill,minmax(min(100%,19rem),1fr)); gap:16px }
  nav a, .shelf button { color:inherit; padding:12px; display:grid; gap:10px; align-content:start; border:1px solid #ffffff21; border-radius:16px; background:#09090b }
  .cover { display:grid; place-items:center; height:11rem; font:italic 7rem/1 Georgia,serif; color:#faf5eb; border-radius:9px; background:radial-gradient(circle at var(--x) 45%,transparent 22%,#faf5eb52 22.5%,transparent 23%),repeating-linear-gradient(var(--angle),#0000 0 8px,#0003 9px 10px),linear-gradient(var(--angle),hsl(var(--hue) 34% 33%),#111114) }
  nav strong, h2, article p, label :is(input,textarea) { font:normal 1.75rem/1.2 Georgia,serif }
  .excerpt { color:#c4c7cd; display:-webkit-box; -webkit-line-clamp:3; -webkit-box-orient:vertical; overflow:hidden }
  article, .editor { margin:auto; max-width:42rem; width:100% }
  h2 { font-size:clamp(2rem,4vw,3.5rem); margin:1rem 0; letter-spacing:-.03em }
  article p { font-size:1.25rem; line-height:1.75; white-space:pre-wrap }
  .shelf { display:flex; gap:12px; overflow:auto; scroll-snap-type:x proximity; padding:4px; margin-bottom:22px }
  .shelf button { flex:0 0 min(17rem,90%); grid-template-columns:3rem 1fr; align-items:center; text-align:left; scroll-snap-align:start }
  .shelf .cover { height:3.5rem; font-size:2rem }
  .shelf button[aria-current=true] { border-color:#b3c7e6 }
  .layout { display:grid; grid-template-columns:1fr 1fr; gap:clamp(16px,4vw,44px) }
  .layout > * { margin:0 }
  label { display:grid; gap:6px; margin-bottom:16px; color:#c4c7cd }
  input, textarea, select { cursor:auto; color:#f1f3f7; width:100%; resize:vertical }
  label :is(input,textarea) { font-size:1.2rem; line-height:1.55 }
  input[type=search] { width:min(100%,20rem) }
  .sticky { position:sticky; bottom:0; background:#09090b; padding:10px; border-radius:12px }
  .plan { padding:12px; margin-bottom:20px; background:#09090b; border-radius:16px }
  .calendar { display:grid; grid-template-columns:repeat(7,1fr); gap:4px; text-align:center }
  .calendar button { padding:0 }
  .calendar button[aria-pressed=true] { background:#faf5eb; color:#000 }
  @media (max-width:46rem) { .layout { grid-template-columns:1fr } h1 { flex-basis:100% } }
  @media (pointer:coarse) { button, input, select, footer a { min-height:44px } }
  @media (prefers-reduced-motion:no-preference) { button, a { transition:border-color .15s } }
  @media (forced-colors:active) { [aria-current=true], [aria-pressed=true] { outline:2px solid Highlight } }
</style>
