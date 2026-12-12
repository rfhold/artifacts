<script>
  import { onMount } from 'svelte'
  import { mcp } from 'shell:bridge'
  import { config } from 'shell:config'
  import { navigation } from 'shell:navigation'
  import { createFeedback } from 'artifact:feedback'
  import { createComments } from 'artifact:comments'

  const feedback = createFeedback({ binding: 'feedback' })
  const comments = createComments({ binding: 'comments' })
  const postPath = id => `/posts/${encodeURIComponent(id)}`
  let posts = $state([])
  let selected = $state('')
  let current = $derived(posts.find(p => p.id === selected) ?? posts[0])
  let draft = $state(null)
  let confirmDelete = $state(false)
  let busy = $state(true)
  let status = $state('Connecting')
  let error = $state('')
  let storeId
  let generation = 0
  const controller = new AbortController()
  const { signal } = controller

  async function call(name, args) {
    const result = await mcp.server('artifacts').callTool({ name, arguments: args }, { signal })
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
    const currentGeneration = ++generation
    const rows = await list('find_records', 'records', { storeId, collection: 'posts' })
    if (generation === currentGeneration) {
      posts = rows.map(r => ({ ...JSON.parse(r.fieldsJson), id: r.key.id, revision: r.revision }))
        .sort((a, b) => a.title.localeCompare(b.title))
    }
  }

  async function connect() {
    try {
      await mcp.ready()
      if (signal.aborted) return
      const stores = await list('list_stores', 'stores', {})
      const storeName = config.storeName ?? 'Example Blog'
      const [store, duplicate] = stores.filter(s => s.spec.name === storeName)
      if (duplicate) throw Error(`More than one store has the name ${storeName}.`)
      if (!store) throw Error(`Cannot find the ${storeName} store.`)
      storeId = store.id
      await refresh()
      busy = false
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
      const id = route.match(/^\/posts\/([^/#?]+)/)?.[1]
      try { selected = id ? decodeURIComponent(id) : '' } catch { selected = '' }
    })
    connect()
    return () => {
      unsubscribe()
      controller.abort()
      comments.destroy()
      feedback.destroy()
    }
  })

  function discuss(node, { id, title }) {
    return comments.attach(node, { resource: { id, title, path: postPath(id) } })
  }

  function start(post) {
    error = ''
    draft = post ? { ...post } : { title: '', body: '' }
    confirmDelete = false
  }

  async function save(remove = false) {
    if (busy || !draft) return
    const id = draft.id ?? Array.from(crypto.getRandomValues(new Uint8Array(12)), n => (n & 31).toString(32)).join('')
    const key = { collection: 'posts', id }
    const target = draft.id ? { key, expectedRevision: draft.revision } : { key }
    const fieldsJson = JSON.stringify({ title: draft.title.trim(), body: draft.body.trim() })
    const mutation = remove ? { delete: target } : { put: { ...target, fieldsJson } }
    busy = true
    error = ''
    try {
      await call('write_batch', { storeId, mutations: [mutation] })
      navigation.push(remove ? '/' : postPath(key.id))
      draft = null
    } catch (e) {
      error = String(e)
    } finally {
      await refresh().catch(e => error = String(e))
      busy = false
    }
  }
</script>

<main>
  <header>
    <h1>Field notes</h1>
    <span>{status}</span>
    {#if status === 'Disconnected'}<button onclick={() => location.reload()}>Reconnect</button>{/if}
    <button onclick={() => feedback.open()}>Feedback</button>
    <button disabled={!!draft} onclick={() => comments.openPanel(current ? { resourceId: current.id } : {})}>Comments</button>
    <button class="primary" disabled={busy || !!draft} onclick={() => start()}>New post</button>
  </header>
  {#if error}<p role="alert">{error}</p>{/if}
  <div class="layout">
    <nav aria-label="Posts">
      <small>Posts / {posts.length}</small>
      {#each posts as post (post.id)}
        <button class:active={current?.id === post.id && !draft} disabled={!!draft}
          onclick={() => navigation.push(postPath(post.id))}>{post.title}</button>
      {/each}
    </nav>
    {#if draft}
      <form data-feedback-private onsubmit={event => { event.preventDefault(); save() }}>
        <label>Title<input required bind:value={draft.title} disabled={busy} /></label>
        <label>Body<textarea rows="14" required bind:value={draft.body} disabled={busy}></textarea></label>
        {#if draft.id && !posts.some(p => p.id === draft.id && p.revision === draft.revision)}
          <p role="alert">This post changed elsewhere. Copy your edits before you cancel and reopen it.</p>
        {/if}
        <footer>
          {#if confirmDelete}
            <strong>Delete this post?</strong>
            <button type="button" disabled={busy} class="danger" onclick={() => save(true)}>Confirm delete</button>
            <button type="button" disabled={busy} onclick={() => confirmDelete = false}>Keep post</button>
          {:else}
            <button class="primary" disabled={busy || !draft.title.trim() || !draft.body.trim()}>
              {draft.id ? 'Save changes' : 'Publish'}
            </button>
            <button type="button" disabled={busy} onclick={() => draft = null}>Cancel</button>
            {#if draft.id}
              <button type="button" class="danger" disabled={busy} onclick={() => confirmDelete = true}>Delete</button>
            {/if}
          {/if}
        </footer>
      </form>
    {:else if current}
      {#key `${current.id}:${current.revision}`}
        <article use:discuss={current}>
          <footer>
            <small>{current.body.trim().split(/\s+/).length} words</small>
            <button onclick={() => start(current)}>Edit post</button>
          </footer>
          <h2 data-comment-id={`${current.id}:title`}>{current.title}</h2>
          <p data-comment-id={current.id}>{current.body}</p>
        </article>
      {/key}
    {:else if !busy}
      <article><h2>Your first post</h2><p>Choose New post to write a note.</p></article>
    {/if}
  </div>
</main>

<style>
  :global(body) { margin: 0; background: #faf8f1; color: #262620; font: 15px/1.5 system-ui, sans-serif }
  main { max-width: 1080px; margin: auto; padding: clamp(16px, 4vw, 48px) }
  header, footer { display: flex; align-items: center; flex-wrap: wrap; gap: 12px }
  header { border-bottom: 2px solid; padding-bottom: 22px }
  h1, h2, article p { font-family: Georgia, serif; font-weight: normal }
  h1 { font-size: 32px; letter-spacing: -.04em; margin: 0 auto 0 0; font-style: italic }
  h2 { font-size: clamp(32px, 5vw, 64px); line-height: 1.06; letter-spacing: -.04em; margin: 28px 0 }
  article p { white-space: pre-wrap; font-size: 20px; line-height: 1.7 }
  span, small, label { color: #656356; font: 600 11px/1.6 system-ui; text-transform: uppercase; letter-spacing: .12em }
  .layout { display: grid; grid-template-columns: minmax(150px, 24%) 1fr; gap: 7%; margin-top: 36px; overflow-wrap: anywhere }
  article, form { max-width: 690px; min-width: 0 }
  footer small { margin-right: auto }
  button { font: 600 14px system-ui; color: inherit; border: 1px solid #cecbbf; background: none; padding: 10px 16px; cursor: pointer; border-radius: 6px }
  nav button { display: block; width: 100%; text-align: left; padding: 14px 6px; border: none; border-bottom: 1px solid #dfdcd0; border-radius: 0 }
  nav small { display: block; padding: 10px 6px }
  button.primary { background: #2f5141; color: white; border-color: #2f5141 }
  button:hover:enabled, .active { background: #e9e9dc; color: #243f31 }
  button:disabled { opacity: .6; cursor: default }
  input, textarea { box-sizing: border-box; display: block; width: 100%; border: 1px solid #cecbbf; background: #fffef9; padding: 12px; margin: 6px 0 22px; font: 19px/1.5 Georgia, serif }
  textarea { resize: vertical }
  .danger, [role=alert] { color: #9f3126; margin-left: auto; overflow-wrap: anywhere }
  @media (max-width: 660px) {
    .layout { display: block; margin-top: 12px }
    nav { margin-bottom: 24px; max-height: 24vh; overflow: auto }
  }
</style>
