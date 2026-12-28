<script>
  import { onMount, tick } from 'svelte'
  import { mcp } from 'shell:bridge'
  import { navigation } from 'shell:navigation'
  import { directionalFocus, shortcuts } from 'shell:input'
  import { overlay } from 'shell:layout'
  import Editor from './Editor.svelte'
  import Response from './Response.svelte'
  import { available, catalogs, denied, expand, frame, json, permissions, request, safeRead } from './protocol.js'
  import { schemaFor } from './schema.js'

  let { alias, warn } = $props()
  const server = $derived(mcp.server(alias))
  const groups = ['Discovery', ...Object.keys(catalogs), 'Subscriptions']
  let info = $state.raw(null)
  let group = $state('Discovery')
  let pages = $state({})
  let selected = $state({})
  let search = $state('')
  let templates = $state.raw(new Map())
  let uri = $state('')
  let subscriptions = $state('')
  let eventName = $state('')
  let changes = $state([])
  let resume = $state('Latest')
  let cursor = $state('')
  let age = $state()
  let streams = $state({})
  let timeline = $state.raw([])
  let response = $state.raw(null)
  let comparison = $state.raw(null)
  let pending = $state(null)
  let error = $state('')
  let blocked = $state([])
  let sheet = $state()
  let mobile = $state(false)
  let root, drawer, confirm, title, output
  let lifetime = new AbortController()
  let draft = $state.raw(null)

  const subscriptionSchema = { type: 'object' }
  const active = $derived(selected[group])
  const allowed = (method, params) => method === 'server/discover' || !blocked.includes(method) && available(info, method, params)
  const canRead = uri => !pending && allowed('resources/read', { uri })
  const follow = uri => call('resources/read', { uri })
  const name = item => item.frontmatter?.name ?? item.name ?? item.uri ?? item.uriTemplate
  const keyFor = (key, item) => json([key, item.uriTemplate ?? item.name])
  const live = $derived(Object.keys(streams).filter(key => streams[key]?.controller))
  const methods = $derived([...new Set(Object.values(catalogs).flatMap(([list,, run]) => [list, run]).concat('subscriptions/listen', 'ping'))])

  function record(entry) {
    timeline = [{ alias, ...entry }, ...timeline.slice(0, 99)]
  }

  function reset() {
    lifetime.abort()
    lifetime = new AbortController()
    pending?.abort()
    pending = null
    for (const stream of Object.values(streams)) stream?.controller?.abort()
    streams = {}
    info = response = comparison = draft = null
    if (confirm.open) confirm.close()
    pages = {}
    selected = {}
    templates = new Map()
    changes = timeline = blocked = []
    search = uri = subscriptions = eventName = cursor = ''
    resume = 'Latest'
    age = undefined
    group = 'Discovery'
  }

  function failure(entry) {
    if (denied(entry.error)) {
      const missingDiscovery = entry.method === 'server/discover' && /BINDING_DENIED/.test(entry.error)
      reset()
      closeDrawer()
      entry = { method: entry.method, status: entry.status, time: entry.time, ms: entry.ms,
        error: missingDiscovery ? 'Discovery is not granted. The host checks each request separately.'
          : 'Access denied. Check the server binding and consent in Configuration, then rediscover.' }
      blocked = missingDiscovery ? [] : methods
    } else if (/CAPABILITY_UNAVAILABLE|method not found|unimplemented|unknown MCP operation/i.test(entry.error)) {
      blocked = [...blocked, entry.method]
    }
    error = entry.error
    return entry
  }

  async function call(method, params = {}) {
    if (pending || !allowed(method, params)) return
    if (method === 'server/discover') reset()
    const controller = new AbortController()
    pending = controller
    error = ''
    const target = alias
    const entry = await request(server, method, params, controller.signal)
    if (entry.status === 'Outcome unknown') warn(`${target} / ${params.name} · ${new Date(entry.time).toLocaleTimeString()}`)
    if (pending !== controller) return
    pending = null
    if (method === 'server/discover') info = entry.response
    response = entry.error ? failure(entry) : entry
    record(response)
  }

  function review(params) {
    if (pending || draft || !allowed('tools/call', params)) return
    draft = params
    overlay(confirm, result => {
      const params = draft
      draft = null
      if (result === 'send' && params && !lifetime.signal.aborted) call('tools/call', params)
    })
  }

  async function load(key, cursor) {
    const [method, field] = catalogs[key]
    if (pages[key]?.busy || !allowed(method)) return
    const previous = pages[key]?.items ?? []
    pages[key] = { items: previous, busy: true }
    const signal = lifetime.signal
    const entry = await request(server, method, cursor ? { cursor } : {}, signal)
    if (signal.aborted) return
    const data = entry.response
    if (!Array.isArray(data?.[field])) {
      const problem = failure({ ...entry, error: entry.error ?? `Missing ${field} in response.`, status: entry.error ? entry.status : 'Error' })
      record(problem)
      if (!signal.aborted) pages[key] = { items: previous, error: problem.error, cursor }
      return
    }
    record(entry)
    const items = [...(cursor ? previous : []), ...data[field].filter(item => item && typeof name(item) === 'string')]
    pages[key] = { items, cursor: data.nextCursor }
    if (!cursor && selected[key]) {
      const old = selected[key]
      selected[key] = items.find(item => name(item) === name(old) && item.uri === old.uri && item.uriTemplate === old.uriTemplate)
    }
  }

  function open(key) {
    group = key
    error = search = ''
    if (catalogs[key] && !pages[key] && allowed(catalogs[key][0])) load(key)
    if (!catalogs[key] || !allowed(catalogs[key][0])) closeDrawer()
  }

  function choose(item) {
    selected[group] = item
    if (group === 'Resources') uri = item.uri
    if (group === 'Templates') uri = ''
    if (group === 'Events') {
      eventName = item?.name ?? ''
      resume = 'Latest'
      cursor = ''
      age = undefined
      streams.Events = undefined
    }
    closeDrawer()
    tick().then(() => title.focus())
  }

  function run(key, item, values) {
    if (key === 'Tools') review({ name: item.name, arguments: values })
    if (key === 'Prompts') call('prompts/get', { name: item.name, arguments: values })
    if (key === 'Templates') uri = expand(item.uriTemplate, new Map(Object.entries(values)))
    if (key === 'Events') {
      if (!eventName.trim()) throw Error('Enter an event name.')
      const params = { name: eventName.trim() }
      if (Object.keys(values).length) params.arguments = values
      if (resume === 'Cursor') params.cursor = cursor
      if (resume === 'Beginning') params.cursor = null
      if (age != null) params.maxAgeMs = age
      watch(key, params)
    }
    if (key === 'Subscriptions') {
      const uris = subscriptions.split('\n').map(line => line.trim()).filter(Boolean)
      for (const change of changes) values[change] = true
      if (uris.length) values.resourceSubscriptions = uris
      watch(key, { notifications: values })
    }
  }

  async function watch(key, params, reconnect = false) {
    const method = key === 'Events' ? 'events/stream' : 'subscriptions/listen'
    if (streams[key]?.controller) return
    if (!allowed(method, params)) {
      error = 'The selected stream or resource is unavailable under the current permissions.'
      return
    }
    const controller = new AbortController()
    const start = performance.now()
    const attempt = reconnect ? streams[key].attempt + 1 : 1
    streams[key] = { controller, params, attempt, count: 0, status: reconnect ? 'Reconnecting' : 'Connecting' }
    const state = streams[key]
    error = ''
    record({ method, params, ms: 0, status: state.status, time: Date.now() })
    try {
      for await (const message of server.stream(method, params, { signal: controller.signal })) {
        if (controller.signal.aborted) return
        const entry = frame(message, start, state.active)
        if (entry.cursor !== undefined) state.cursor = entry.cursor
        if (message.method.endsWith('/active')) state.active = true
        if (message.params?.truncated) state.truncated = true
        state.count++
        state.last = entry.ms
        state.status = entry.status
        record(entry)
        if (group === key) response = entry
      }
      state.status = 'Complete'
    } catch (e) {
      if (!controller.signal.aborted) {
        state.status = denied(e) ? 'Denied' : 'Error'
        record(failure({ method, time: Date.now(), status: state.status, error: String(e), ms: Math.round(performance.now() - start) }))
        return
      }
    } finally {
      if (state === streams[key]) {
        state.controller = null
        if (controller.signal.aborted) state.status = 'Stopped'
        if (state.status !== 'Error') record({ method, time: Date.now(), status: state.status, ms: Math.round(performance.now() - start) })
      }
    }
  }

  function closeDrawer() {
    if (sheet) navigation.replace('/')
  }

  function inspect(entry) {
    response = entry
    closeDrawer()
    tick().then(() => output.focus())
  }

  onMount(() => {
    const size = matchMedia('(max-width: 48rem)')
    const resize = () => {
      mobile = size.matches
      if (!mobile) closeDrawer()
    }
    resize()
    size.addEventListener('change', resize)
    const unsubscribe = navigation.subscribe(route => {
      sheet = mobile && ['/discovery', '/timeline'].includes(route) ? route.slice(1) : ''
      if (sheet && !drawer.open) {
        overlay(drawer, closeDrawer)
        tick().then(() => drawer.querySelector('button')?.focus())
      } else if (!sheet && drawer.open) drawer.close()
    })
    const move = event => directionalFocus(confirm.open ? confirm : drawer.open ? drawer : root, event.key)
    const release = shortcuts(root, { ArrowDown: move, ArrowUp: move })
    call('server/discover')
    return () => {
      unsubscribe()
      release()
      size.removeEventListener('change', resize)
      lifetime.abort()
      pending?.abort()
      pending = null
      for (const stream of Object.values(streams)) stream?.controller?.abort()
      streams = {}
    }
  })
</script>

{#snippet discovery()}
  <nav aria-label="Server discovery" class="stack">
    <h2>Discovery</h2>
    {#each groups as key}
      {@const list = catalogs[key]?.[0]}
      {@const enabled = list ? allowed(list) || (key === 'Resources' && allowed('resources/read')) ||
        (key === 'Events' && allowed('events/stream')) : key === 'Discovery' || allowed('subscriptions/listen')}
      <button aria-pressed={group === key} disabled={!enabled} onclick={() => open(key)}>
        {key === 'Discovery' ? 'Overview' : key}
        <small>{!enabled ? 'Unavailable' : streams[key]?.controller ? 'Live' : pages[key]?.items.length ?? ''}</small>
      </button>
      {#if group === key && list && allowed(list)}
        {@const page = pages[key]}
        <div class="branch">
          <div class="dot-row">
            <input type="search" aria-label={`Filter ${group}`} placeholder="Filter" bind:value={search} />
            <button disabled={page?.busy || !!streams[key]?.controller} onclick={() => load(key)}>Refresh</button>
          </div>
          {#if page?.error}<p role="alert">{page.error}</p>{/if}
          <div class="items">
            {#each page?.items.filter(item => [name(item), item.uri, item.uriTemplate].join(' ').toLowerCase().includes(search.toLowerCase())) ?? [] as item}
              <button aria-pressed={item === active} disabled={!!streams[key]?.controller} onclick={() => choose(item)}>
                {name(item)}
                {#if item.uriTemplate || (item.uri && item.uri !== name(item))}<small>{item.uriTemplate ?? item.uri}</small>{/if}
              </button>
            {:else}
              <small>{page?.busy ? 'Loading…' : 'No matches.'}</small>
            {/each}
          </div>
          {#if page?.cursor}<button disabled={page.busy} onclick={() => load(key, page.cursor)}>Load more</button>{/if}
          {#if key === 'Resources'}<button onclick={closeDrawer}>Enter URI</button>{/if}
          {#if key === 'Events' && !streams[key]?.controller && allowed('events/stream')}
            <button onclick={() => choose(undefined)}>Enter event name</button>
          {/if}
          {#if streams[key]?.controller}<button onclick={closeDrawer}>View stream</button>{/if}
        </div>
      {/if}
    {/each}
  </nav>
{/snippet}

{#snippet history()}
  <div class="dot-row">
    <h2>Timeline · {timeline.length}</h2>
    <button onclick={() => { timeline = []; comparison = response = null }}>Clear</button>
  </div>
  <small>Last 100 entries for this server. Requests and results stay in memory.</small>
  <div class="entries">
    {#each timeline as entry (entry)}
      <details>
        <summary>
          <small>{new Date(entry.time).toLocaleTimeString()}</small>
          <code>{entry.method}</code>
          <span class:failed={['Error', 'Denied', 'Outcome unknown', 'Truncated'].includes(entry.status)}>{entry.status} · {entry.ms} ms</span>
        </summary>
        {#if entry.cursor !== undefined}<p>Cursor: <code>{entry.cursor}</code></p>{/if}
        <div class="dot-row">
          <button onclick={() => inspect(entry)}>Inspect</button>
          <button onclick={() => { comparison = entry; closeDrawer() }}>Pin for comparison</button>
          {#if safeRead(entry.method) && entry.params}
            <button disabled={!!pending || !allowed(entry.method, entry.params)} onclick={() => { closeDrawer(); call(entry.method, entry.params) }}>Replay read</button>
          {/if}
        </div>
      </details>
    {:else}<p>No requests yet.</p>{/each}
  </div>
{/snippet}

<div class="workbench" bind:this={root}>
  {#if mobile}
    <div class="dot-row">
      <button onclick={() => navigation.push('/discovery')}>Discovery</button>
      <button onclick={() => navigation.push('/timeline')}>Timeline · {timeline.length}</button>
    </div>
  {:else}
    <aside class="dot-panel">{@render discovery()}</aside>
  {/if}
  <div class="stack">
    <section class="dot-panel">
      <div class="dot-row">
        <h2 tabindex="-1" bind:this={title}>{group === 'Discovery' ? alias : group}{active ? ` / ${name(active)}` : ''}</h2>
        {#each live as key}
          <button onclick={() => streams[key].controller.abort()}>Stop {key.toLowerCase()}</button>
        {/each}
        {#if pending}<button onclick={() => pending.abort()}>Cancel request</button>{/if}
      </div>
      {#if error}<p role="alert">{error}</p>{/if}
      {#if group === 'Discovery'}
        <div class="dot-row">
          <button class="primary" disabled={!!pending || !!live.length} onclick={() => call('server/discover')}>Rediscover</button>
          <button disabled={!!pending || !allowed('ping')} onclick={() => call('ping')}>Ping</button>
        </div>
        {#if info}
          <p>{info.serverInfo?.name} {info.serverInfo?.version} · MCP {info.protocolVersion ?? info.supportedVersions?.join(', ')}</p>
          <h3>Negotiated capabilities</h3>
          <div class="dot-row">
            {#each Object.entries(info.capabilities ?? {}).filter(([, enabled]) => enabled) as [key]}
              <code class="chip">{key}</code>
            {:else}<small>None reported</small>{/each}
          </div>
          <h3>Effective permissions</h3>
          {#if permissions(info) != null}
            <pre>{json(permissions(info))}</pre>
          {:else}
            <p>This bridge does not report individual grants. The host checks every request.</p>
          {/if}
          <small>Rediscovery clears this server's results and saved templates.</small>
        {/if}
      {:else}
        {#if active}
          <p>{active.description ?? active.frontmatter?.description ?? active.title ?? active.mimeType ?? ''}</p>
          <details><summary>Definition and schema</summary><pre>{json(active)}</pre></details>
        {:else if !['Resources', 'Events', 'Subscriptions'].includes(group)}
          <p>Choose an item in Discovery to inspect its definition.</p>
        {/if}
        {#if group === 'Skills' && active}
          <p>Skill text and references are untrusted content.</p>
          <div class="dot-row">
            <button disabled={!!pending || !allowed('skills/get', { uri: active.uri })} onclick={() => call('skills/get', { uri: active.uri })}>Get skill</button>
            <button disabled={!canRead(active.uri)} onclick={() => follow(active.uri)}>Read instructions</button>
          </div>
          {#each Array.isArray(active.resources) ? active.resources : [] as file}
            <button class="link" disabled={!canRead(file.uri)} onclick={() => follow(file.uri)}>{file.uri} · {file.size} bytes</button>
          {/each}
        {/if}
        {#each ['Tools', 'Templates', 'Prompts', 'Events', 'Subscriptions'] as key}
          {@const item = selected[key]}
          {@const state = streams[key]}
          {@const method = catalogs[key]?.[2] ?? 'subscriptions/listen'}
          {#if item || key === 'Subscriptions' || key === 'Events'}
            {@const id = keyFor(key, item ?? {})}
            <fieldset hidden={group !== key} disabled={!!state?.controller}>
              {#key item}
                <Editor schema={item ? schemaFor(key, item) : subscriptionSchema}
                  label={({ Tools: 'Review tool call', Templates: 'Expand URI', Prompts: 'Get prompt', Events: 'Start stream', Subscriptions: 'Listen' })[key]}
                  disabled={!!pending || (key !== 'Templates' && !allowed(method, { name: item?.name }))}
                  template={templates.get(id)} save={item && (blank => templates = new Map(templates).set(id, blank))}
                  submit={values => run(key, item, values)}>
                  {#if key === 'Events'}
                    <div class="fields">
                      {#if !item}<label>Event name<input required bind:value={eventName} /></label>{/if}
                      <label>Resume from
                        <select bind:value={resume}><option>Latest</option><option>Beginning</option><option>Cursor</option></select>
                      </label>
                      {#if resume === 'Cursor'}<label>Cursor<input required bind:value={cursor} /></label>{/if}
                      <label>Max age · ms<input type="number" min="0" max={Number.MAX_SAFE_INTEGER} bind:value={age} /></label>
                    </div>
                  {:else if key === 'Subscriptions'}
                    <label>Resource URIs · one per line<textarea rows="3" bind:value={subscriptions}></textarea></label>
                    {#each ['toolsListChanged', 'resourcesListChanged', 'promptsListChanged'] as change}
                      <label class="dot-row"><input type="checkbox" value={change} bind:group={changes} /> {change}</label>
                    {/each}
                  {/if}
                </Editor>
              {/key}
            </fieldset>
          {/if}
        {/each}
        {#if group === 'Resources' || group === 'Templates'}
          <label>Resource URI<input bind:value={uri} /></label>
          <div class="dot-row">
            <button class="primary" disabled={!uri || !canRead(uri)} onclick={() => follow(uri)}>Read resource</button>
            <button disabled={!uri || !allowed('subscriptions/listen') || !!streams.Subscriptions?.controller}
              onclick={() => { subscriptions = uri; open('Subscriptions') }}>Subscribe</button>
          </div>
        {/if}
        {#if streams[group]}
          {@const state = streams[group]}
          <p role="status">{state.status} · Attempt {state.attempt} · {state.count} messages {state.last != null ? `· Last at +${state.last} ms` : ''}</p>
          {#if state.truncated}<p role="alert">History truncated. Refresh the snapshot before relying on this stream.</p>{/if}
          {#if state.cursor !== undefined}<p>Cursor: <code>{state.cursor}</code></p>{/if}
          {#if !state.controller}
            <button disabled={!!pending} onclick={() => watch(group, state.cursor == null ? state.params : { ...state.params, cursor: state.cursor }, true)}>
              Reconnect {state.cursor != null ? 'from cursor' : 'with previous filters'}
            </button>
          {/if}
        {/if}
      {/if}
    </section>
    <section class="dot-panel">
      <div class="dot-row">
        <h2 tabindex="-1" bind:this={output}>Response</h2>
        {#if comparison}<button onclick={() => comparison = null}>Unpin comparison</button>{/if}
        {#if pending}<span role="status">Waiting for a response…</span>{/if}
      </div>
      <div class:compare={!!comparison}>
        {#if comparison}<Response entry={comparison} {canRead} {follow} />{/if}
        {#if response}
          {#key response}<Response entry={response} {canRead} {follow} />{/key}
        {:else}<p>No response yet.</p>{/if}
      </div>
    </section>
    {#if !mobile}<section class="dot-panel">{@render history()}</section>{/if}
  </div>
  <dialog class="dot-drawer" aria-label={sheet || 'Panel'} bind:this={drawer}>
    {#if sheet}
      <div><button onclick={closeDrawer}>Close</button></div>
      {#if sheet === 'timeline'}{@render history()}{:else}{@render discovery()}{/if}
    {/if}
  </dialog>
  <dialog aria-labelledby="confirm-title" bind:this={confirm}>
    <h2 id="confirm-title">Confirm tool call</h2>
    <p>This may change external state. Check the server and arguments before sending once.</p>
    <strong>{alias} / {draft?.name}</strong>
    <pre>{json(draft)}</pre>
    <div class="dot-row">
      <button onclick={() => confirm.close()}>Cancel</button>
      <button class="primary" onclick={() => confirm.close('send')}>Confirm and send</button>
    </div>
  </dialog>
</div>
