<script>
  import { onMount } from 'svelte'
  import { mcp } from 'shell:bridge'
  import Tool from './Tool.svelte'
  import { args, expand, json, variables } from './protocol'

  let { alias, history, record, clear } = $props()
  const server = $derived(mcp.server(alias))
  const catalogs = {
    Tools: ['tools/list', 'tools'],
    Resources: ['resources/list', 'resources'],
    Templates: ['resources/templates/list', 'resourceTemplates'],
    Events: ['events/list', 'events']
  }
  const tabs = ['Discovery', ...Object.keys(catalogs), 'Subscriptions', 'Activity']
  let tab = $state('Discovery')
  let pages = $state({})
  let selected = $state({})
  let active = $derived(selected[tab])
  let search = $state('')
  let uri = $state('')
  let subscriptions = $state('')
  let filters = $state('{}')
  let toolsListChanged = $state(false)
  let resourcesListChanged = $state(false)
  let eventName = $state('')
  let eventArgs = $state('')
  let resume = $state('Latest')
  let cursor = $state('')
  let age = $state()
  let streams = $state({})
  let messages = $state({})
  let errors = $state({})
  let result = $state.raw(null)
  let pending = $state(null)
  const lifetime = new AbortController()

  function log(method, data, failed = false) {
    const entry = { alias, method, data, failed }
    record(entry)
    return entry
  }

  async function request(method, params, signal) {
    const start = performance.now()
    try {
      const response = await server.request(method, params, { signal })
      const ms = Math.round(performance.now() - start)
      return log(method, { params, response, ms }, !!response.isError)
    } catch (e) {
      log(method, { params, error: String(e) }, true)
      throw e
    }
  }

  async function call(method, params = {}) {
    if (pending) return
    pending = new AbortController()
    result = null
    try { result = await request(method, params, pending.signal) }
    catch (e) { result = { method, failed: true, data: { error: String(e) } } }
    finally { pending = null }
  }

  async function load(key, cursor) {
    const [method, field] = catalogs[key]
    const previous = cursor ? pages[key].items : []
    pages[key] = { items: previous, busy: true }
    try {
      const entry = await request(method, cursor ? { cursor } : {}, lifetime.signal)
      const response = entry.data.response
      const items = [...previous, ...response[field]]
      pages[key] = { items, cursor: response.nextCursor }
      if (!cursor && key === 'Tools') selected.Tools = pages[key].items[0]
    } catch (e) { pages[key] = { items: previous, error: String(e), cursor } }
  }

  function open(key) {
    tab = key
    search = ''
    if (catalogs[key] && !pages[key]) load(key)
  }

  function choose(item) {
    selected[tab] = item
    if (tab === 'Resources') uri = item.uri
    if (tab === 'Templates') uri = ''
    if (tab === 'Events') {
      eventName = item.name
      cursor = ''
      resume = 'Latest'
      eventArgs = ''
    }
  }

  function subscribe() {
    subscriptions = uri
    open('Subscriptions')
  }

  function start() {
    const key = tab
    errors[key] = ''
    try {
      if (key === 'Subscriptions') {
        const notifications = args(filters)
        if (toolsListChanged) notifications.toolsListChanged = true
        if (resourcesListChanged) notifications.resourcesListChanged = true
        const uris = subscriptions.split('\n').map(v => v.trim()).filter(Boolean)
        if (uris.length) notifications.resourceSubscriptions = uris
        watch(key, 'subscriptions/listen', { notifications })
      } else {
        const params = { name: eventName.trim() }
        if (eventArgs.trim()) params.arguments = args(eventArgs)
        if (resume === 'Cursor') params.cursor = cursor
        if (resume === 'Beginning') params.cursor = null
        if (age != null) params.maxAgeMs = age
        watch(key, 'events/stream', params)
      }
    } catch (e) { errors[key] = String(e) }
  }

  async function watch(key, method, params) {
    const controller = new AbortController()
    streams[key] = controller
    log(method, { params })
    try {
      for await (const message of server.stream(method, params, { signal: controller.signal })) {
        if (key === 'Events' && typeof message.params?.cursor === 'string') {
          cursor = message.params.cursor
          resume = 'Cursor'
        }
        log(message.method, message.params)
        messages[key] = [message, ...(messages[key] ?? []).slice(0, 49)]
      }
    } catch (e) {
      if (!controller.signal.aborted) errors[key] = String(e)
    } finally {
      log(method, errors[key] || (controller.signal.aborted ? 'Stopped' : 'Complete'), !!errors[key])
      streams[key] = null
    }
  }

  onMount(() => {
    call('server/discover')
    return () => {
      lifetime.abort()
      pending?.abort()
      Object.values(streams).forEach(controller => controller?.abort())
    }
  })
</script>

<nav>
  {#each tabs as name}
    <button aria-pressed={tab === name} onclick={() => open(name)}>
      {name}{#if streams[name]} <span class="live">Live</span>{/if}
    </button>
  {/each}
</nav>

{#if tab === 'Activity'}
  <section>
    <div class="row"><h2>Recent activity</h2><button onclick={clear}>Clear history</button></div>
    {#each history as entry (entry)}
      <details>
        <summary class:failed={entry.failed}>
          <small>{entry.time} / {entry.alias}</small> {entry.method} {entry.failed ? '· Error' : ''}
        </summary>
        <pre>{json(entry.data)}</pre>
      </details>
    {:else}<p>No requests yet.</p>{/each}
  </section>
{:else}
  <div class="grid" class:catalog={!!catalogs[tab]}>
    {#if catalogs[tab]}
      {@const page = pages[tab]}
      <aside>
        <div class="row">
          <strong>{tab} · {page?.items.length ?? 0}</strong>
          <button disabled={page?.busy} onclick={() => load(tab)}>Refresh</button>
        </div>
        <input type="search" aria-label="Filter list" placeholder="Filter list" bind:value={search} />
        {#if page?.error}<p role="alert">{page.error}</p>{/if}
        <div class="items">
          {#each page?.items.filter(item => [item.name, item.uri, item.uriTemplate].join(' ').toLowerCase().includes(search.toLowerCase())) ?? [] as item}
            <button aria-pressed={item === active} disabled={!!streams[tab]} onclick={() => choose(item)}>
              {item.name ?? item.uri ?? item.uriTemplate}
              {#if item.uri || item.uriTemplate}<small>{item.uri ?? item.uriTemplate}</small>{/if}
            </button>
          {:else}
            <p>{page?.busy ? 'Loading…' : 'No matches.'}</p>
          {/each}
          {#if page?.cursor}<button onclick={() => load(tab, page.cursor)}>Load more</button>{/if}
        </div>
      </aside>
    {/if}

    <section>
      {#if tab === 'Discovery'}
        <small>Bound server</small>
        <h2>{alias}</h2>
        <p>Inspect the server version, capabilities and instructions.</p>
        <button class="primary" disabled={!!pending} onclick={() => call('server/discover')}>Discover</button>
        <button disabled={!!pending} onclick={() => call('ping')}>Ping</button>
      {:else if tab === 'Tools'}
        {#if active}
          {#key active}<fieldset disabled={!!pending}><Tool tool={active} {call} /></fieldset>{/key}
        {:else}
          <p>Choose a tool to inspect its input schema.</p>
        {/if}
      {:else if tab === 'Resources' || tab === 'Templates'}
        <h2>{active?.name ?? 'Read a resource'}</h2>
        {#if active}<p>{active.description ?? active.mimeType ?? ''}</p>{/if}
        {#if tab === 'Templates' && active}
          <code>{active.uriTemplate}</code>
          {#key active}
            <form onsubmit={e => { e.preventDefault(); uri = expand(active.uriTemplate, new FormData(e.currentTarget)) }}>
              {#each variables(active.uriTemplate) as name}
                <label>{name}<input {name} /></label>
              {/each}
              <button>Expand URI</button>
            </form>
          {/key}
        {/if}
        <label>Resource URI<input bind:value={uri} /></label>
        <button class="primary" disabled={!uri || !!pending} onclick={() => call('resources/read', { uri })}>Read resource</button>
        <button disabled={!uri} onclick={subscribe}>Subscribe</button>
      {:else}
        <h2>{tab}</h2>
        <form onsubmit={e => { e.preventDefault(); start() }}>
          <fieldset disabled={!!streams[tab]}>
            {#if tab === 'Subscriptions'}
              <label><input type="checkbox" bind:checked={toolsListChanged} /> Tool list changes</label>
              <label><input type="checkbox" bind:checked={resourcesListChanged} /> Resource list changes</label>
              <label>Resource URIs · one per line<textarea bind:value={subscriptions} rows="4"></textarea></label>
              <label>Additional filters · JSON<textarea bind:value={filters} rows="4"></textarea></label>
            {:else}
              {#if active}<details><summary>Event schema</summary><pre>{json(active)}</pre></details>{/if}
              <label>Event name<input required bind:value={eventName} /></label>
              <label>Arguments · JSON<textarea rows="4" placeholder="Optional" bind:value={eventArgs}></textarea></label>
              <label>Resume from
                <select bind:value={resume}>
                  <option value="Latest">Latest · omit cursor</option>
                  <option value="Beginning">Beginning · null cursor</option>
                  <option>Cursor</option>
                </select>
              </label>
              {#if resume === 'Cursor'}<label>Cursor<input bind:value={cursor} /></label>{/if}
              <label>Max age · ms<input type="number" min="0" max={Number.MAX_SAFE_INTEGER} bind:value={age} /></label>
            {/if}
          </fieldset>
          {#if streams[tab]}
            <button type="button" onclick={() => streams[tab].abort()}>Stop</button>
          {:else}
            <button class="primary">{tab === 'Events' ? 'Start stream' : 'Listen'}</button>
          {/if}
          {#if errors[tab]}<p role="alert">{errors[tab]}</p>{/if}
        </form>
      {/if}
    </section>

    <section class="output">
      {#if ['Subscriptions', 'Events'].includes(tab)}
        <div class="row"><strong>Messages</strong><button onclick={() => messages[tab] = []}>Clear</button></div>
        {#each messages[tab] ?? [] as message}
          <h3>{message.method}</h3>
          <pre>{json(message.params)}</pre>
        {:else}<p>No messages yet.</p>{/each}
      {:else}
        <div class="row">
          <strong>Last response</strong>
          {#if pending}<button onclick={() => pending.abort()}>Cancel</button>{/if}
        </div>
        {#if result}
          <h3 class:failed={result.failed}>
            {result.method} {result.failed ? '· Error' : ''} {result.data.ms != null ? `· ${result.data.ms} ms` : ''}
          </h3>
          <pre>{json(result.data.response ?? result.data.error)}</pre>
        {:else}<p>{pending ? 'Waiting for a response…' : 'No response yet.'}</p>{/if}
      {/if}
    </section>
  </div>
{/if}
