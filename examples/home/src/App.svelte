<script>
  import { onMount, tick } from 'svelte'
  import { mcp } from 'shell:bridge'
  import { config } from 'shell:config'
  import { navigation } from 'shell:navigation'
  import 'shell:dot'
  import { directionalFocus } from 'shell:input'
  import { clock, discover, groups, overview, profile, roomsOf, snapshot, stateSubscription, stateText, streamRecovery, title } from './home.js'
  import { controls, displayValue, send } from './controls.js'
  import Activity from './Activity.svelte'
  import ControlPanel from './ControlPanel.svelte'
  import Cameras from './Cameras.svelte'
  import Tasks from './Tasks.svelte'
  import './home.css'

  const options = profile(config)
  const tabs = { '/': 'Overview', '/rooms': 'Rooms', '/devices': 'Devices',
    ...(options.tasks ? { '/tasks': 'Tasks' } : {}),
    ...(options.cameras ? { '/cameras': 'Cameras' } : {}),
    ...(!options.display ? { '/activity': 'Activity', '/rules': 'Automations' } : {}) }
  let path = $state(navigation.current())
  let group = $derived(path.startsWith('/devices/') ? path.slice(9) : '')
  let page = $derived(group ? '/devices' : Object.hasOwn(tabs, path) ? path : '/')
  let data = $state.raw(null)
  let capabilities = $state.raw({ actions: [] })
  let items = $derived(data?.items ?? [])
  let devices = $derived(items.filter(item => item.domain !== 'camera'))
  let rooms = $derived(roomsOf(devices, options.roomLayout))
  let counts = $derived(Object.groupBy(devices, item => item.group))
  let room = $state('')
  let search = $state('')
  let term = $derived(search.trim().toLowerCase())
  let rows = $derived(devices.filter(item =>
    (!group || group === item.group) && (page !== '/rooms' || !room || room === item.room) &&
    (!term || [item.name, item.device, item.room, item.floor, item.labels, item.id, item.device_class, groups[item.group]].join(' ').toLowerCase().includes(term))))
  let selectedId = $state('')
  let selected = $derived(devices.find(item => item.id === selectedId))
  let unit = $state('')
  let controlProfile = $derived({ ...options, direct: capabilities.direct, temperatureUnit: options.temperatureUnit || unit })
  let choices = $derived(selected ? controls(selected, capabilities.actions, controlProfile) : [])
  let now = $state(Date.now())
  let busy = $state(false)
  let error = $state('')
  let subscribed = $state(false)
  let streamStale = $state(false)
  const recovery = streamRecovery(value => { streamStale = value })
  let tasks = $state()
  let taskGuard = $state.raw(null)
  let idle = $state(false)
  let review = $state.raw(null)
  let result = $state('')
  let operation = $state('')
  let disabled = $derived(!data || streamStale || now - data.at > 60000 || Boolean(error) || !!operation)
  let uncertain = $state(false)
  let uncertainAt = $state(0)
  let searchBox = $state()
  let sheet = $state()
  let confirm = $state()
  let main = $state()
  let plan = $state(false)
  let trigger = $state('')
  let condition = $state('')
  let action = $state('')
  let server = $state.raw()
  let connection, stream, request, command, timer, queue, lastInput = Date.now()
  let streamKey = '', retryAfter = 0
  let failures = 0
  const positions = new Map()

  function clear() {
    request?.abort()
    stream?.abort()
    clearTimeout(queue)
    queue = null
    retryAfter = 0
    clearTimeout(timer)
    if (command && operation) {
      uncertain = operation !== 'check'
      uncertainAt = Date.now()
    }
    command?.abort()
    operation = ''
    result = ''
    review = null
    data = null
    selectedId = search = room = trigger = condition = action = ''
    capabilities = { actions: [] }
    subscribed = false
    streamStale = false
    busy = false
    sheet?.close()
    confirm?.close()
  }
  function schedule() {
    queue ??= setTimeout(() => {
      queue = null
      if (busy || operation) schedule()
      else refresh()
    }, 2000)
  }
  async function subscribe() {
    const subscription = stateSubscription(devices, capabilities.stream)
    const key = JSON.stringify(subscription)
    if (key !== streamKey || !subscription) {
      stream?.abort()
      subscribed = false
      streamKey = key
    }
    if (!subscription || (stream && !stream.signal.aborted) || Date.now() < retryAfter) return
    const watcher = new AbortController()
    stream = watcher
    const lost = () => {
      if (watcher.signal.aborted) return
      subscribed = false
      recovery.interrupt()
      watcher.abort()
      schedule()
      retryAfter = Date.now() + 30000
    }
    let watchdog = setTimeout(lost, 35000)
    try {
      for await (const frame of server.streamEvents(subscription, { signal: watcher.signal })) {
        if (watcher.signal.aborted) return
        clearTimeout(watchdog)
        watchdog = setTimeout(lost, 35000)
        if (frame.method === 'notifications/events/active') {
          subscribed = true
          recovery.interrupt()
        }
        if (frame.method === 'notifications/events/terminated') break
        if (frame.params?.truncated) recovery.interrupt()
        if (frame.method !== 'notifications/events/heartbeat' || frame.params?.truncated) schedule()
      }
    } catch { /* Periodic snapshots continue without a stream. */ }
    finally { clearTimeout(watchdog) }
    lost()
  }
  async function refresh() {
    if (document.hidden || !connection || connection.signal.aborted || busy || operation || idle) return
    busy = true
    clearTimeout(timer)
    const controller = new AbortController()
    request = controller
    const recovered = recovery.begin()
    try {
      await mcp.ready()
      controller.signal.throwIfAborted()
      if (!mcp.servers().includes('home')) throw Error('Unbound')
      server ??= mcp.server('home')
      const next = await discover(server, options, controller.signal)
      controller.signal.throwIfAborted()
      capabilities = next
      const latest = await snapshot(server, options, next, controller.signal)
      if (controller.signal.aborted) return
      data = latest
      recovered()
      subscribe()
      if (room && !rooms.some(area => area.name === room)) room = ''
      now = Date.now()
      failures = 0
      error = ''
      if (selectedId && !selected) {
        sheet?.close()
        confirm?.close()
        selectedId = ''
        review = null
      }
    } catch (reason) {
      if (controller.signal.aborted) return
      clear()
      failures++
      error = reason.message === 'Unbound' ? 'Connect the home server in Artifacts.' :
        'Home unavailable. Check your connection and access. The next refresh will try again.'
    } finally {
      if (request === controller) {
        busy = false
        timer = setTimeout(refresh, failures ? Math.min(60000, 5000 * 2 ** failures) : 30000)
      }
    }
  }
  function visible() {
    if (document.hidden) clear()
    else refresh()
  }
  function input() { lastInput = Date.now() }
  function follow(event) {
    if (event.defaultPrevented || event.button || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return
    const link = event.target.closest?.('.home a[href]')
    if (!link || link.target || link.hasAttribute('download')) return
    const routes = [...Object.keys(tabs), ...Object.keys(groups).map(key => `/devices/${key}`)]
    const target = routes.find(route => navigation.href(route) === link.href)
    if (!target) return
    event.preventDefault()
    navigation.push(target)
  }
  function key(event) {
    input()
    if (event.metaKey || event.altKey || event.ctrlKey || event.target.closest?.('input,select,textarea')) return
    if (event.key === '/' && searchBox && !sheet?.open && !confirm?.open) {
      event.preventDefault()
      searchBox.focus()
    }
    if (!event.key.startsWith('Arrow') || !main) return
    if (directionalFocus(main.querySelector('dialog:modal:last-of-type') ?? main.querySelector('dialog:modal') ?? main, event.key)) event.preventDefault()
  }
  onMount(() => {
    connection = new AbortController()
    const stop = navigation.subscribe(next => {
      if (path === next) return
      positions.set(path, window.scrollY)
      path = next
      search = ''
      confirm?.close()
      sheet?.close()
      review = null
      tick().then(() => window.scrollTo(0, positions.get(next) ?? 0))
    })
    visible()
    const clockId = setInterval(() => {
      now = Date.now()
      if (options.display && !idle && now - lastInput > 90000) {
        clear()
        idle = true
        navigation.replace('/')
      }
    }, 5000)
    return () => {
      stop()
      connection.abort()
      clearInterval(clockId)
      clear()
    }
  })
  function chooseRoom(name) {
    room = room === name && page === '/rooms' ? '' : name
    navigation.push('/rooms')
  }
  function select(item) {
    unit = ''
    selectedId = item.id
    tick().then(() => sheet?.showModal())
  }
  function preview(item, choice) {
    if (disabled || uncertain || review) return
    review = { item, choice }
    tick().then(() => confirm?.showModal())
  }
  async function submit() {
    if (!review || disabled || uncertain || document.hidden || Date.now() - data.at > 60000) return
    const { item, choice } = review
    confirm.close()
    review = null
    sheet?.close()
    request?.abort()
    busy = false
    operation = 'check'
    result = ''
    const controller = new AbortController()
    command = controller
    const status = await send(server, item, choice, capabilities.actions, controlProfile, controller.signal, phase => { operation = phase })
    if (controller.signal.aborted) return
    operation = ''
    result = {
      observed: 'The latest observation matches your request.',
      unverified: 'Home Assistant accepted the request. The effect remains unverified.',
      changed: 'State or access changed. No command sent. Check the latest observation.',
      unknown: 'Command outcome unknown. Check the device before any new request.',
    }[status]
    uncertain = status === 'unknown'
    uncertainAt = Date.now()
    refresh()
  }
</script>

<svelte:head><title>Home</title></svelte:head>
<svelte:window ononline={refresh} onkeydown={key} onpointerdown={input} onclick={follow} />
<svelte:document onvisibilitychange={visible} />

{#snippet tile(item)}
  {@const quick = !uncertain && controls(item, capabilities.actions, options).find(control =>
    !control.field && (item.domain === 'scene' ||
      ['fan', 'light', 'switch'].includes(item.domain) && control.expected === (item.state === 'on' ? 'off' : 'on')))}
  <article class="device" class:lit={item.state === 'on'}>
    <button class="tile" onclick={() => select(item)}>
      <small>{groups[item.group]} · {item.room}</small>
      <strong>{item.name}</strong><span>{stateText(item)}</span>
      <small>Updated {clock(item.last_updated)}</small>
    </button>
    {#if quick}<button class="quick" aria-label={`${quick.label}: ${item.name}`} {disabled}
      onclick={() => preview(item, quick)}>{quick.label}</button>{/if}
  </article>
{/snippet}

<main data-dot class="home" class:display={options.display} bind:this={main}>
  <header>
    <h1>Home</h1>
    <time>{new Date(now).toLocaleTimeString([], {hour: 'numeric', minute: '2-digit'})}</time>
    {#if !idle}<button disabled={busy || !!operation} onclick={() => { tasks?.refresh(); refresh() }}>{busy ? 'Refresh…' : 'Refresh'}</button>{/if}
  </header>
  {#if idle}
    <section class="panel"><h2>Display asleep</h2><button onclick={() => { input(); idle = false; refresh() }}>Show overview</button></section>
  {:else}
    <nav aria-label="Home pages">
      {#each Object.entries(tabs) as [url, label]}
        <a href={navigation.href(url)} aria-current={url === page ? 'page' : undefined}>{label}</a>
      {/each}
    </nav>
    {#if uncertain || operation || result}
      <div class="notice" role="status">
        {#if operation}
          {{ check: 'Check device access…', sent: 'Command in progress…', observe: 'Check observed state…' }[operation]}
        {:else if uncertain}
          Command outcome unknown. Check the device before any new request.
          <button disabled={!data || data.at < uncertainAt} onclick={() => { uncertain = false; result = '' }}>I checked the device</button>
        {:else}
          {result} <button onclick={() => { result = '' }}>Dismiss</button>
        {/if}
      </div>
    {/if}
    {#if error}<p class="notice" role="alert">{error}</p>
    {:else if !data}<p role="status">Connect to Home Assistant…</p>
    {:else}
      <p class="status" class:warn={streamStale || now - data.at > 60000}>
        {streamStale || now - data.at > 60000 ? 'Stale' : subscribed ? 'Connected' : 'Last check'} · {clock(data.at)}
        {#if !options.controls || !capabilities.actions.length} · Devices read only{/if}
        {#if data.partial} · Partial inventory{/if}
        {#if data.roomsPartial} · Room coverage incomplete{/if}
        {#if data.privateGap} · Private updates unavailable{/if}
      </p>
      {#if page === '/tasks' && options.tasks}
        {#if capabilities.tasks}
          <Tasks bind:this={tasks} bind:guard={taskGuard} {server}
            tools={options.readOnlyDomains.includes('todo') ? [] : capabilities.taskTools} />
        {:else}
          <p>Home Assistant lists unavailable. Check task access.</p>
        {/if}
      {:else if !items.length && page !== '/activity'}<p>No devices available for this account.</p>
      {:else if page === '/cameras'}
        <Cameras items={items.filter(item => item.camera_uri)} {server} />
      {:else if page === '/activity'}
        {#if data.messages}
          <section class="panel">
            <h2>Home Assistant inbox</h2>
            <small>Latest notifications · Temporary history</small>
            {#each data.messages as message (message.id)}
              <details><summary>{message.title ?? 'Notification'} · {clock(message.observed_at)}</summary><p>{message.message}</p></details>
            {:else}<p>No notifications.</p>{/each}
          </section>
        {/if}
        <Activity {server} items={devices} {now} enabled={capabilities.history} {select} />
      {:else if page === '/rules'}
        <section class="panel">
          <h2>Automations</h2>
          <p>Home Assistant owns native rules. This preview stays local and cannot run or change a rule.</p>
          {#each devices.filter(item => item.domain === 'automation') as item}
            <button class="row" onclick={() => select(item)}>{item.name}<strong>{stateText(item)}</strong></button>
          {:else}<small>No native automation states available.</small>{/each}
          <h3>Rule preview</h3>
          <div class="actions">
            <label>When <select bind:value={trigger}><option value="">Choose a trigger</option>
              {#each devices as item}<option value={item.id}>{item.name} changes</option>{/each}
            </select></label>
            <label>If <select bind:value={condition}><option value="">Always</option>
              {#each devices.filter(item => ['on', 'off'].includes(item.state)) as item}
                <option value={item.id}>{item.name} is on</option>
              {/each}
            </select></label>
            <label>Then <select bind:value={action}>
              <option value="">Choose a proposal</option>
              <option>Show a reminder</option><option>Request a device review</option>
            </select></label>
          </div>
          {#if devices.some(item => item.id === trigger) && action}
            <p role="status">Preview only · {condition && devices.find(item => item.id === condition)?.state !== 'on'
              ? 'Condition unmet or unknown' : action} · No active owner</p>
          {/if}
        </section>
      {:else}
        {#if page === '/'}
          {#if data.messages?.length}
            <a href={navigation.href('/activity')}>Home Assistant · {data.messages.length} recent notifications</a>
          {/if}
          <section class="shelf" aria-label="Overview">
            {#each overview(devices) as [key, name, value]}
              <a class="summary" href={navigation.href(`/devices/${key}`)}><small>{name}</small><strong>{value}</strong></a>
            {/each}
          </section>
        {/if}
        {#if page !== '/devices'}
          <div class="heading"><h2>Rooms</h2>
            <button aria-pressed={plan} onclick={() => { plan = !plan }}>{plan ? 'Room list' : 'Room plan'}</button></div>
          <section class={plan ? 'plan' : 'shelf'} aria-label="Room selection">
            {#each rooms as { name, items: contents, floor, wide, tall }}
              <button class="room" class:wide class:tall aria-pressed={room === name && page === '/rooms'} onclick={() => chooseRoom(name)}>
                {#if floor}<small>{floor}</small>{/if}
                <strong>{name}</strong>
                <small>{contents.length} items · {contents.filter(item => item.state === 'on' && item.domain === 'light').length} lights on</small>
              </button>
            {/each}
          </section>
          {#if plan}<small>Schematic room order · Not to scale</small>{/if}
        {/if}
        {#if page !== '/rooms'}
          <div class="heading"><h2>Devices</h2><small>{devices.length} items</small></div>
          <section class="shelf" aria-label="Device groups">
            <a aria-current={page === '/devices' && !group ? 'true' : undefined} href={navigation.href('/devices')}>All</a>
            {#each Object.entries(groups) as [key, label]}
              {#if counts[key]?.length}<a aria-current={group === key ? 'true' : undefined}
                href={navigation.href(`/devices/${key}`)}>{label} · {counts[key].length}</a>{/if}
            {/each}
          </section>
        {/if}
        <div class="heading">
          <h2>{page === '/rooms' ? room || 'All rooms' : groups[group] ?? (page === '/' ? 'Recent changes' : 'All devices')}</h2>
          <input bind:this={searchBox} type="search" aria-label="Find devices" bind:value={search} placeholder="Find a device or room" aria-keyshortcuts="/" />
        </div>
        <section class="tiles" aria-label="Device states">
          {#each (page === '/' && !term ? [...rows].sort((a,b) => Date.parse(b.last_changed) - Date.parse(a.last_changed)).slice(0, 8) : rows) as item (item.id)}
            {@render tile(item)}
          {:else}<p>No matches. Choose another group or clear the search.</p>{/each}
        </section>
      {/if}
      <dialog class="dot-drawer" bind:this={sheet} aria-label="Device details" onclose={() => { selectedId = '' }}>
        {#if selected}
          <div class="heading"><h2>{selected.name}</h2><button onclick={() => sheet.close()}>Close</button></div>
          <small>{selected.room} · {selected.device || title(selected.domain)}</small>
          <p class="reading">{stateText(selected)}</p>
          {#if selected.values?.current_temperature != null}
            <span>Current temperature: {selected.values.current_temperature}{selected.temperature_unit ?? options.temperatureUnit ?? ''}</span>
          {/if}
          <small>Updated {clock(selected.last_updated)}</small>
          {#if selected.domain === 'climate' && options.controls && capabilities.actions.includes('climate.set_temperature') &&
            !(selected.temperature_unit || selected.unit_of_measurement || options.temperatureUnit)}
            <label>Confirm the Home Assistant temperature unit
              <select bind:value={unit}>
                <option value="">Choose unit</option><option value="°C">Celsius</option><option value="°F">Fahrenheit</option>
              </select>
            </label>
          {/if}
          {#key `${selected.id}/${unit}`}
            <ControlPanel item={selected} {choices} disabled={disabled || uncertain} {preview} />
          {/key}
          <details><summary>Source details</summary><p>Home Assistant · {selected.id}</p><p>Last change {clock(selected.last_changed)}</p></details>
        {/if}
      </dialog>
      <dialog bind:this={confirm} aria-label="Review command" onclose={() => { review = null }}>
        {#if review}
          {@const { item, choice } = review}
          <h2>{choice.label}{choice.field ? ` · ${displayValue(choice, choice.value)}` : ''}</h2>
          <h3>{item.name} · {item.room}</h3><p>{item.id} · {stateText(item)}</p>
          <small>{choice.action}{choice.field ? ` · ${choice.field} = ${choice.field === 'percentage' ? Math.round(choice.value) : choice.value}` : ''}</small>
          {#if item.domain === 'scene'}<p class="warn">This scene can affect multiple devices. Check its actions in Home Assistant first.</p>{/if}
          <div class="actions">
            <button onclick={() => confirm.close()}>Cancel</button>
            <button class="primary" disabled={disabled || uncertain || !items.some(device => device.id === item.id)} onclick={submit}>Confirm once</button>
          </div>
        {/if}
      </dialog>
    {/if}
  {/if}
</main>
