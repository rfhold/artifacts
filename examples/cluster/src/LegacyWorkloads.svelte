<script>
  import { onMount, tick, untrack } from 'svelte'
  import { mcp } from 'shell:bridge'
  import { navigation } from 'shell:navigation'
  import { href, objectPath } from './status.js'
  import {
    ALL_NAMESPACES, KINDS, KIND_NAMES, issue, issueText, kindLabel, objectKey,
    observeNamespace, readClusters, readNamespaces, relationships,
  } from './explorer.js'

  let { route, foreground, revoke } = $props()
  const CONNECTION = {
    idle: 'No namespace selected',
    connecting: 'Connecting',
    reconnecting: 'Reconnecting',
    live: 'Live updates',
    resynced: 'Live · history reset',
    degraded: 'Stream degraded',
    disconnected: 'Disconnected',
    reset: 'Stream reset',
    access: 'Access denied',
    unavailable: 'Connection unavailable',
  }

  const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' })
  let server
  let clusterRequest
  let namespaceRequest
  let observer
  let active = false

  let clusters = $state({})
  let namespaces = $state({})
  let cluster = $state('')
  let namespace = $state('')
  let catalogBusy = $state(false)
  let namespaceBusy = $state(false)
  let connection = $state('idle')
  let lists = $state({})
  let filter = $state('pod')
  let search = $state('')
  let selected = $state(null)
  let detail = $state({})
  let detailHeading = $state()
  let searchInput = $state()
  let namespaceSelect = $state()
  let resourceList = $state()
  let selectedButton

  let all = $derived(namespace === ALL_NAMESPACES)
  let resources = $derived(KIND_NAMES.flatMap(kind => lists[kind]?.items ?? []))
  let visibleKinds = $derived(filter === 'workloads' ? KIND_NAMES.filter(kind => kind !== 'pod') : [filter])
  let rows = $derived.by(() => {
    const term = search.trim().toLowerCase()
    const order = { bad: 0, wait: 1, neutral: 2, good: 3 }
    return resources.filter(item => visibleKinds.includes(item.kind) &&
      `${item.name} ${item.namespace} ${resourceStatus(item).label}`.toLowerCase().includes(term))
      .sort((a, b) => order[resourceStatus(a).tone] - order[resourceStatus(b).tone]
        || a.namespace.localeCompare(b.namespace) || a.name.localeCompare(b.name))
  })
  let snapshotCount = $derived(visibleKinds.filter(kind => lists[kind]?.items).length)
  let pendingKinds = $derived(visibleKinds.filter(kind => !lists[kind]))
  let complete = $derived(visibleKinds.every(kind => lists[kind] && !lists[kind].error && !lists[kind].truncated))
  let failedKinds = $derived(visibleKinds.filter(kind => lists[kind]?.error))
  let truncatedKinds = $derived(visibleKinds.filter(kind => lists[kind]?.truncated))
  let resource = $derived(detail.resource ?? (selected && resources.find(item => objectKey(item) === objectKey(selected))) ?? selected)
  let links = $derived(resource ? relationships(resources, resource) : null)
  let podCount = $derived(lists.pod?.items?.length)
  let podSummary = $derived.by(() => {
    const counts = { good: 0, wait: 0, bad: 0, neutral: 0 }
    for (const pod of lists.pod?.items ?? []) counts[resourceStatus(pod).tone]++
    return counts
  })
  let workloadCount = $derived(KIND_NAMES.some(kind => kind !== 'pod' && lists[kind]?.items)
    ? resources.length - (podCount ?? 0) : '—')

  onMount(() => {
    active = true
    return () => {
      active = false
      clusterRequest?.abort()
      namespaceRequest?.abort()
      observer?.stop()
    }
  })

  $effect(() => {
    if (!foreground) {
      observer?.stop()
      namespaceRequest?.abort()
      clusterRequest?.abort()
      return
    }
    untrack(() => {
      if (!server || !clusters.items) loadCatalog()
      else if (namespace) startObserver()
      else if (cluster) loadNamespaces()
    })
  })

  $effect(() => {
    if (route.view !== 'workloads') return
    if (route.cluster && route.cluster !== cluster && clusters.items?.some(item => item.name === route.cluster)) {
      chooseCluster(route.cluster)
      return
    }
    if (route.kind && namespace && route.cluster === cluster &&
        (!selected || selected.kind !== route.kind || selected.name !== route.name ||
         selected.namespace !== route.namespace || selected.uid !== route.uid)) {
      showDetail({ kind: route.kind, name: route.name, namespace: route.namespace, uid: route.uid })
    } else if (!route.kind && selected) {
      selected = null
      detail = {}
      observer?.select(null)
    }
  })

  async function loadCatalog() {
    clusterRequest?.abort()
    const controller = new AbortController()
    clusterRequest = controller
    const { signal } = controller
    catalogBusy = true
    try {
      await mcp.ready()
      if (signal.aborted) return
      if (!mcp.servers().includes('homelab')) throw new Error('Unbound MCP server: homelab')
      server = mcp.server('homelab')
      const page = await readClusters(server, signal)
      if (signal.aborted) return
      clusters = page
      if (!page.items.some(item => item.name === cluster)) {
        chooseCluster(page.items.find(item => item.name === route.cluster)?.name ?? page.items[0]?.name ?? '')
      }
    } catch (error) {
      if (!signal.aborted) {
        clusters = { error: issue(error) }
        if (clusters.error === 'access') revoke(false)
      }
    } finally {
      if (!signal.aborted) catalogBusy = false
    }
  }

  function chooseCluster(name) {
    namespaceRequest?.abort()
    cluster = name
    namespaces = {}
    namespaceBusy = false
    chooseNamespace('')
    if (cluster) loadNamespaces()
  }

  async function loadNamespaces() {
    namespaceRequest?.abort()
    const controller = new AbortController()
    namespaceRequest = controller
    const { signal } = controller
    namespaceBusy = true
    try {
      const page = await readNamespaces(server, cluster, signal)
      if (signal.aborted) return
      namespaces = page
      const names = page.items.map(item => item.name)
      if (namespace === ALL_NAMESPACES && names.length) return
      if (namespace && namespace !== ALL_NAMESPACES && (names.includes(namespace) || page.truncated)) return
      chooseNamespace(names.length ? ALL_NAMESPACES : '')
    } catch (error) {
      if (!signal.aborted) {
        namespaces = { error: issue(error) }
        if (namespaces.error === 'access') revoke(false)
      }
    } finally {
      if (!signal.aborted) namespaceBusy = false
    }
  }

  function chooseNamespace(name) {
    observer?.stop()
    observer = undefined
    namespace = name
    selected = null
    detail = {}
    lists = {}
    connection = 'idle'
    if (name && foreground) startObserver()
  }

  function startObserver() {
    observer?.stop()
    observer = observeNamespace(server, { cluster, namespace }, {
      connection: value => {
        connection = value
        if (value === 'access' || value === 'unavailable') revoke(false)
      },
      list: (kind, page) => {
        if (page.error === 'access' && !lists[kind]?.items) {
          lists[kind] = page
          return
        }
        lists[kind] = page.error ? { ...lists[kind], error: page.error } : page
        if (page.error === 'access') lists[kind] = page
      },
      detail: page => {
        if (page.error === 'access') {
          selected = null
          detail = page
          revoke(false)
          return
        }
        detail = page.error ? { ...detail, error: page.error } : page
      },
    })
    if (selected) observer.select(selected)
  }

  function chooseView(value) {
    filter = value
  }

  function shortcuts(event) {
    if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return
    if (event.key === 'Escape' && selected) {
      closeDetail()
      return
    }
    if (!(event.target instanceof Element) || event.target.closest('input, select, textarea, [contenteditable]')) return
    switch (event.key.toLowerCase()) {
      case 'p': chooseView('pod'); break
      case 'w': chooseView('workloads'); break
      case 'n': namespaceSelect?.focus(); break
      case '/': searchInput?.focus(); break
      case 'arrowdown':
      case 'arrowup': {
        if (event.target !== document.body && !event.target.closest('.resource-row')) return
        const buttons = [...(resourceList?.querySelectorAll('button') ?? [])]
        const current = buttons.indexOf(event.target)
        const next = current < 0 ? 0 : current + (event.key === 'ArrowDown' ? 1 : -1)
        buttons[next]?.focus()
        break
      }
      default: return
    }
    event.preventDefault()
  }

  function refresh() {
    if (!active) return
    if (!server || !clusters.items?.length || clusters.error) loadCatalog()
    if (cluster) loadNamespaces()
    observer?.refresh()
  }

  async function inspect(object, trigger) {
    if (trigger) selectedButton = trigger
    navigation.push(objectPath(cluster, object))
  }

  async function showDetail(object) {
    selected = object
    detail = {}
    observer?.select(object)
    await tick()
    detailHeading?.focus()
  }

  async function closeDetail() {
    selected = null
    detail = {}
    observer?.select(null)
    navigation.push(href('workloads', cluster))
    await tick()
    selectedButton?.focus()
  }

  function statusTone(status) {
    if (/^(running|ready|active|complete|completed|succeeded|available|healthy)$/i.test(status ?? '')) return 'good'
    if (/^(failed|error|crashloopbackoff|imagepullbackoff|unavailable)$/i.test(status ?? '')) return 'bad'
    if (/^(pending|progressing|terminating|degraded|suspended|not_ready)$/i.test(status ?? '')) return 'wait'
    return 'neutral'
  }

  function resourceStatus(item) {
    if (item.kind === 'pod' && item.status === 'Running') {
      const containers = item.container_statuses?.items ?? []
      const blocked = containers.find(container => container.reason && statusTone(container.reason) === 'bad')
      if (blocked) return { label: blocked.reason, tone: 'bad' }
      if (item.conditions?.some(condition => condition.condition_type === 'Ready' && condition.status !== 'True')
        || containers.some(container => container.kind === 'regular' && container.ready === false)) {
        return { label: 'Not ready', tone: 'wait' }
      }
    }
    if (item.status) return { label: item.status, tone: statusTone(item.status) }
    const details = item.details ?? {}
    const desired = details.desired_replicas ?? details.desired_nodes
    const ready = details.ready_replicas ?? details.ready_nodes
    if (desired != null && ready != null) {
      return { label: `${ready}/${desired} ready`, tone: Number(ready) >= Number(desired) ? 'good' : 'wait' }
    }
    const condition = item.conditions?.find(value => value.status === 'True' && ['Failed', 'Complete'].includes(value.condition_type))
    if (condition) return { label: condition.condition_type, tone: statusTone(condition.condition_type) }
    if (details.suspended === 'true') return { label: 'Suspended', tone: 'wait' }
    return { label: 'Unknown', tone: 'neutral' }
  }

  function date(value) {
    const timestamp = Date.parse(value)
    return Number.isNaN(timestamp) ? value : dateFormat.format(timestamp)
  }

  function caption(key) {
    const text = key.replaceAll('_', ' ')
    return text.charAt(0).toUpperCase() + text.slice(1)
  }
</script>

<svelte:head>
  <title>Cluster Explorer</title>
</svelte:head>

{#snippet icon(name, size = 18)}
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    {#if name === 'cluster'}
      <path d="M12 2.8 21 8v8l-9 5.2L3 16V8l9-5.2Z M12 8v4.2l3.7 2.1m-3.7-2.1-3.7 2.1"/>
      <circle cx="12" cy="7.4" r="1.1"/><circle cx="7.8" cy="14.7" r="1.1"/><circle cx="16.2" cy="14.7" r="1.1"/>
    {:else if name === 'workloads'}
      <path d="m12 3 9 5-9 5-9-5 9-5Zm-9 9 9 5 9-5M3 16l9 5 9-5"/>
    {:else if name === 'pod'}
      <path d="m12 3 8 4.5v9L12 21l-8-4.5v-9L12 3Z M4 7.5l8 4.6 8-4.6m-8 4.6V21"/>
    {:else if name === 'refresh'}
      <path d="M20 11a8 8 0 0 0-13.8-4.5L3 10m0 0V4m0 6h6m-5 3a8 8 0 0 0 13.8 4.5L21 14m0 0v6m0-6h-6"/>
    {:else if name === 'search'}
      <circle cx="10.5" cy="10.5" r="6"/><path d="m15 15 5 5"/>
    {:else if name === 'chevron'}
      <path d="m9 6 6 6-6 6"/>
    {:else if name === 'close'}
      <path d="m6 6 12 12m0-12L6 18"/>
    {:else}
      <circle cx="12" cy="12" r="9"/><path d="M12 8v4m0 4h.01"/>
    {/if}
  </svg>
{/snippet}

{#snippet badge(item)}
  {@const status = resourceStatus(item)}
  <span class="badge {status.tone}"><span></span>{status.label}</span>
{/snippet}

<svelte:window onkeydown={shortcuts} />
<div class="app">
  <header class="bar">
    <div class="shell bar-inner">
      <div class="brand"><div class="mark">{@render icon('cluster', 23)}</div><span>Homelab<span class="wide"> / Kubernetes</span></span></div>
      <span class="connection" data-mode={connection} role="status"><span></span>{CONNECTION[connection]}</span>
    </div>
  </header>

  <div class="shell legacy-main">
    <div class="intro">
      <div>
        <div class="eyebrow">KUBERNETES INVENTORY</div>
        <h1>Cluster Explorer</h1>
        <p>Inspect workloads, Pods, and their relationships across namespaces.</p>
      </div>
      <button class="refresh" type="button" onclick={refresh} disabled={catalogBusy || namespaceBusy}>
        {@render icon('refresh', 16)} <span>Refresh</span>
      </button>
    </div>

    <section class="scope" aria-label="Kubernetes scope">
      <label>
        <span>Cluster</span>
          <select value={cluster} onchange={event => navigation.push(href('workloads', event.currentTarget.value))} disabled={!clusters.items?.length}>
          {#if !cluster}<option value="">{catalogBusy ? 'Loading clusters…' : 'No cluster selected'}</option>{/if}
          {#each clusters.items ?? [] as item (item.name)}<option value={item.name}>{item.name}</option>{/each}
        </select>
      </label>
      <label>
        <span>Namespace</span>
        <select bind:this={namespaceSelect} value={namespace} onchange={event => chooseNamespace(event.currentTarget.value)} disabled={!namespaces.items?.length}>
          {#if !namespace}<option value="">{namespaceBusy ? 'Loading namespaces…' : 'No namespace selected'}</option>{/if}
          {#if namespaces.items?.length}<option value={ALL_NAMESPACES}>All namespaces</option>{/if}
          {#if namespace && !all && namespaces.items && !namespaces.items.some(item => item.name === namespace)}
            <option value={namespace}>{namespace}</option>
          {/if}
          {#each namespaces.items ?? [] as item (item.name)}<option value={item.name}>{item.name}</option>{/each}
        </select>
      </label>
      <div class="context">
        <span>Context</span>
        <strong>{clusters.items?.find(item => item.name === cluster)?.context ?? '—'}</strong>
      </div>
    </section>

    {#if clusters.error || namespaces.error || clusters.truncated || namespaces.truncated || ['access', 'unavailable', 'degraded', 'reconnecting', 'disconnected', 'reset', 'resynced'].includes(connection)}
      <div class="notices" role="status">
        {#if clusters.error}<p>{@render icon('notice', 16)}{issueText(clusters.error, 'the cluster catalog')}</p>{/if}
        {#if namespaces.error}<p>{@render icon('notice', 16)}{issueText(namespaces.error, 'the namespace list')}</p>{/if}
        {#if clusters.truncated || namespaces.truncated}<p>{@render icon('notice', 16)}Scope results are partial. Some clusters or namespaces are absent from this list.</p>{/if}
        {#if namespace}
          {#if connection === 'access' || connection === 'unavailable'}
            <p>{@render icon('notice', 16)}{issueText(connection, 'live updates')} Refresh after access returns.</p>
          {:else if connection === 'resynced' || connection === 'reset'}
            <p>{@render icon('notice', 16)}The event history has a gap. The explorer requests fresh snapshots.</p>
          {:else if ['degraded', 'reconnecting', 'disconnected'].includes(connection)}
            <p>{@render icon('notice', 16)}Live updates are interrupted. Snapshots on screen may be stale.</p>
          {/if}
        {/if}
      </div>
    {/if}

    {#if namespace}
      <div class="workspace" class:inspecting={selected}>
        <section class="inventory" aria-labelledby="inventory-heading">
          <div class="inventory-heading">
            <div>
              <div class="eyebrow">{all ? 'CLUSTER INVENTORY' : 'NAMESPACE INVENTORY'}</div>
              <h2 id="inventory-heading">{all ? 'All namespaces' : namespace}</h2>
            </div>
            <div class="modes" aria-label="Resource view">
              <button type="button" aria-pressed={filter === 'pod'} aria-keyshortcuts="P" onclick={() => chooseView('pod')}>
                {@render icon('pod', 16)} Pods <span>{podCount ?? '—'}</span>
              </button>
              <button type="button" aria-pressed={filter !== 'pod'} aria-keyshortcuts="W" onclick={() => chooseView('workloads')}>
                {@render icon('workloads', 16)} Workloads <span>{workloadCount}</span>
              </button>
            </div>
          </div>
          <div class="summary" aria-label="Pod status summary">
            <span><b>{podCount ?? '—'}</b> Pods</span>
            <span class="good"><b>{podCount == null ? '—' : podSummary.good}</b> Ready / complete</span>
            <span class="wait"><b>{podCount == null ? '—' : podSummary.wait}</b> Pending / not ready</span>
            <span class="bad"><b>{podCount == null ? '—' : podSummary.bad}</b> Failed / blocked</span>
            <span><b>{podCount == null ? '—' : podSummary.neutral}</b> Other</span>
            {#if lists.pod?.truncated}<small>Partial Pod counts · server limit</small>
            {:else if lists.pod?.error && podCount != null}<small>Last available Pod counts</small>{/if}
          </div>
          <p class="keys"><kbd>p</kbd> Pods <kbd>w</kbd> Workloads <kbd>n</kbd> Namespace <kbd>/</kbd> Filter <kbd>↑</kbd><kbd>↓</kbd> Rows <kbd>Enter</kbd> Details</p>
          <div class="filters">
            <label class="search">
              {@render icon('search', 16)}
              <input type="search" aria-label="Filter by name, namespace, or status" placeholder="Filter by name, namespace, or status…" bind:this={searchInput} bind:value={search} />
            </label>
            {#if filter !== 'pod'}
              <select class="kind-select" aria-label="Workload kind" value={filter} onchange={event => chooseView(event.currentTarget.value)}>
                <option value="workloads">All workload kinds</option>
                {#each KIND_NAMES.filter(kind => kind !== 'pod') as kind}
                  <option value={kind}>{KINDS[kind][1]}</option>
                {/each}
              </select>
            {/if}
          </div>

          {#if failedKinds.length || truncatedKinds.length || (pendingKinds.length && snapshotCount)}
            <div class="list-notes" role="status">
              {#if failedKinds.length}
                <p>{@render icon('notice', 16)}<span>Could not refresh {failedKinds.map(kind => KINDS[kind][1]).join(', ')}.
                  {#if failedKinds.some(kind => lists[kind].error === 'access')} Review Homelab MCP access in Artifacts.{/if}
                  {#if failedKinds.some(kind => lists[kind].items)} Last available snapshots stay on screen.{/if}</span></p>
              {/if}
              {#if truncatedKinds.length}<p>{@render icon('notice', 16)}Partial results for {truncatedKinds.map(kind => KINDS[kind][1]).join(', ')}. The server limited these snapshots.</p>{/if}
              {#if pendingKinds.length && snapshotCount}<p>More resource snapshots are on the way.</p>{/if}
            </div>
          {/if}

          {#if rows.length}
            <div class="resource-labels" aria-hidden="true"><span>Name</span><span>{all ? 'Namespace' : 'Kind'}</span><span>Status</span><span></span></div>
            <ul class="resources" bind:this={resourceList}>
              {#each rows as item (objectKey(item))}
                <li>
                  <button class="resource-row" class:chosen={selected && objectKey(selected) === objectKey(item)}
                    type="button" aria-pressed={Boolean(selected && objectKey(selected) === objectKey(item))}
                    onclick={event => inspect(item, event.currentTarget)}>
                    <span class="name"><span class="resource-icon">{@render icon(item.kind === 'pod' ? 'pod' : 'workloads', 16)}</span><strong>{item.name}</strong></span>
                    <span class="kind">
                      {#if all}{item.namespace}{#if item.kind !== 'pod'}<small>{kindLabel(item.kind)}</small>{/if}
                      {:else}{kindLabel(item.kind)}{/if}
                    </span>
                    <span class="row-status">{@render badge(item)}
                      {#if item.kind === 'pod' && Number(item.details?.restarts) > 0}<small>{item.details.restarts} restarts</small>{/if}
                    </span>
                    <span class="arrow">{@render icon('chevron', 16)}</span>
                  </button>
                </li>
              {/each}
            </ul>
            <div class="inventory-footer">{rows.length} {rows.length === 1 ? 'resource shown' : 'resources shown'}{complete ? '' : ' · partial view'}</div>
          {:else}
            <div class="empty">
              <div class="empty-icon">{@render icon(filter === 'pod' ? 'pod' : 'workloads', 24)}</div>
              {#if !snapshotCount && pendingKinds.length}
                <strong>Loading snapshots</strong><p>{all ? 'The explorer is reading the cluster inventory.' : 'The explorer is reading this namespace.'}</p>
              {:else if !snapshotCount}
                <strong>Snapshots unavailable</strong><p>Check the notice above or try Refresh.</p>
              {:else if !complete}
                <strong>No matches in the available snapshots</strong><p>Other resources may exist outside this partial view.</p>
              {:else if search.trim()}
                <strong>No matching resources</strong><p>Change the name filter to see more resources.</p>
              {:else}
                <strong>No resources of this kind</strong><p>Choose another workload kind or view.</p>
              {/if}
            </div>
          {/if}
        </section>

        {#if selected && resource && links}
          <aside class="details" aria-labelledby="detail-heading">
            <div class="detail-heading">
              <div>
                <div class="eyebrow">{kindLabel(resource.kind)}</div>
                <h2 id="detail-heading" tabindex="-1" bind:this={detailHeading}>{resource.name}</h2>
              </div>
              <button type="button" class="close" aria-label="Close resource details" onclick={closeDetail}>{@render icon('close', 19)}</button>
            </div>
            <div class="detail-content">
              <div class="detail-status">{@render badge(resource)} <span>{resource.namespace}</span></div>
              {#if detail.error}
                <p class="detail-note" role="status">
                  {detail.error === 'replaced' ? 'A new object has replaced this resource. Select the new row to inspect it.' : issueText(detail.error, 'the exact resource')}
                  The last available snapshot remains visible.
                </p>
              {:else if !detail.resource}
                <p class="detail-note" role="status">Loading the exact resource snapshot…</p>
              {/if}

              <section class="detail-section">
                <h3>Overview</h3>
                <dl>
                  <dt>API version</dt><dd>{resource.api_version ?? '—'}</dd>
                  <dt>Created</dt><dd>{resource.created_at ? date(resource.created_at) : '—'}</dd>
                  {#each Object.entries(resource.details ?? {}) as [key, value] (key)}
                    <dt>{caption(key)}</dt><dd>{key.endsWith('_time') ? date(value) : value}</dd>
                  {/each}
                </dl>
                {#if resource.details_truncated}<p class="detail-note">The server limited the overview fields.</p>{/if}
              </section>

              <section class="detail-section">
                <h3>Relationships</h3>
                {#if links.owners.length}
                  <h4>Owners</h4>
                  <ul class="relations">
                    {#each links.owners as owner}
                      <li>
                        {#if owner.resource}
                          {@render relationship(owner.resource)}
                        {:else}
                          <span>{owner.reference.name}</span><small>{kindLabel(owner.reference.kind)} · outside the available snapshots</small>
                        {/if}
                      </li>
                    {/each}
                  </ul>
                {/if}
                {#if links.children.length}
                  <h4>Direct dependents</h4>
                  <ul class="relations">{#each links.children as child (objectKey(child))}<li>{@render relationship(child)}</li>{/each}</ul>
                {/if}
                {#if links.pods.some(pod => !links.children.includes(pod))}
                  <h4>Indirect Pods</h4>
                  <ul class="relations">
                    {#each links.pods.filter(pod => !links.children.includes(pod)) as pod (objectKey(pod))}<li>{@render relationship(pod)}</li>{/each}
                  </ul>
                {/if}
                {#if !links.owners.length && !links.children.length}<p class="detail-note">No relationships in the available snapshots.</p>{/if}
                {#if KIND_NAMES.some(kind => !lists[kind] || lists[kind].truncated || lists[kind].error)}
                  <p class="detail-note">Some namespace snapshots are incomplete. Dependencies may be missing.</p>
                {/if}
              </section>

              {#if resource.conditions?.length}
                <section class="detail-section">
                  <h3>Conditions</h3>
                  <ul class="observations">
                    {#each resource.conditions as condition}
                      <li><strong>{condition.condition_type}</strong><span>{condition.status}{condition.reason ? ` · ${condition.reason}` : ''}</span></li>
                    {/each}
                  </ul>
                </section>
              {/if}

              {#if resource.container_statuses}
                <section class="detail-section">
                  <h3>Containers</h3>
                  <ul class="observations">
                    {#each resource.container_statuses.items as container}
                      <li>
                        <strong>{container.name}</strong><span>{caption(container.kind)} · {container.state}{container.reason ? ` · ${container.reason}` : ''}</span>
                        <span>{container.restart_count} restarts{container.ready === null ? '' : container.ready ? ' · Ready' : ' · Not ready'}</span>
                      </li>
                    {:else}
                      <li>No container statuses in this snapshot.</li>
                    {/each}
                  </ul>
                  {#if resource.container_statuses.truncated}<p class="detail-note">The server returned {resource.container_statuses.returned} of {resource.container_statuses.count} containers.</p>{/if}
                </section>
              {/if}
            </div>
          </aside>
        {/if}
      </div>
    {:else}
      <div class="scope-empty empty">
        <div class="empty-icon">{@render icon('cluster', 26)}</div>
        {#if catalogBusy || namespaceBusy}
          <strong>Loading Kubernetes scope</strong><p>The explorer is reading the Homelab MCP catalog.</p>
        {:else if clusters.error || namespaces.error}
          <strong>Kubernetes scope unavailable</strong><p>Check the notice above or try Refresh.</p>
        {:else if cluster}
          <strong>No namespaces returned</strong><p>Choose another cluster or refresh the list.</p>
        {:else}
          <strong>No clusters returned</strong><p>Refresh to check the configured cluster catalog again.</p>
        {/if}
      </div>
    {/if}
  </div>
</div>

{#snippet relationship(item)}
  <button type="button" class="relation" onclick={() => inspect(item)}>
    <span>{item.name}<small>{kindLabel(item.kind)}</small></span>{@render icon('chevron', 15)}
  </button>
{/snippet}

<style>
  :global(*) { box-sizing: border-box; }
  :global(html) { color-scheme: dark; background: #0b111c; }
  :global(body) { margin: 0; }
  .app {
    --surface: #131d2b;
    --raised: #1c293b;
    --ink: #edf3fa;
    --muted: #a9bbd2;
    --line: #2c3c52;
    --control-line: #526681;
    --blue: #96c7ff;
    --sky: #223957;
    --good: #92e4bb;
    --good-bg: #18362e;
    --warn: #ffd492;
    --warn-bg: #3b2b18;
    --bad: #ffaab7;
    --bad-bg: #43232f;
    min-height: 100vh;
    color: var(--ink);
    font: 14px/1.5 system-ui, sans-serif;
  }
  .shell { width: min(1380px, 100%); margin-inline: auto; padding-inline: clamp(16px, 4vw, 60px); }
  .bar { border-bottom: 1px solid var(--line); background: var(--surface); }
  .bar-inner, .intro, .inventory-heading, .detail-heading { display: flex; align-items: center; justify-content: space-between; gap: 16px; }
  .bar-inner { min-height: 65px; }
  .brand { display: flex; align-items: center; gap: 11px; font-weight: 740; }
  .wide { margin-inline-start: 7px; color: var(--muted); font-weight: 500; }
  .mark { display: grid; place-items: center; width: 35px; height: 35px; border-radius: 10px; color: white; background: #194d8d; }
  .connection, .badge { display: inline-flex; align-items: center; gap: 6px; width: fit-content; border-radius: 20px; padding: 4px 9px; font-size: 12px; line-height: 1.35; font-weight: 690; }
  .connection, .badge.neutral { background: var(--raised); color: var(--muted); }
  .connection > span, .badge > span { flex: none; width: 7px; height: 7px; background: currentColor; border-radius: 50%; }
  .connection[data-mode="live"], .connection[data-mode="resynced"], .badge.good, .summary .good { color: var(--good); background: var(--good-bg); }
  .connection[data-mode="disconnected"], .connection[data-mode="reset"], .connection[data-mode="degraded"], .badge.wait, .summary .wait { color: var(--warn); background: var(--warn-bg); }
  .connection[data-mode="access"], .connection[data-mode="unavailable"], .badge.bad, .summary .bad { color: var(--bad); background: var(--bad-bg); }
  .legacy-main { padding-top: 20px; padding-bottom: 44px; }
  .intro { align-items: end; margin-bottom: 16px; }
  .eyebrow { color: var(--blue); font-size: 11px; font-weight: 780; letter-spacing: .13em; text-transform: uppercase; }
  h1, h2, h3, h4, p { margin: 0; }
  h1 { font-size: clamp(28px, 4vw, 40px); line-height: 1.12; letter-spacing: -.045em; margin-block: 4px; }
  h2 { font-size: 24px; line-height: 1.2; letter-spacing: -.025em; overflow-wrap: anywhere; }
  h3 { font-size: 14px; margin-bottom: 10px; }
  h4 { color: var(--muted); font-size: 12px; margin: 11px 0 4px; }
  .intro p, .context span, .empty p { color: var(--muted); }
  button, select, input { font: inherit; color: inherit; }
  button, select { cursor: pointer; }
  button:disabled, select:disabled { opacity: .68; cursor: default; }
  :is(button, input, select, h2):focus-visible { outline: 2px solid var(--blue); outline-offset: 2px; }
  .refresh { display: inline-flex; align-items: center; justify-content: center; gap: 8px; min-height: 42px; padding: 0 14px; background: var(--surface); border: 1px solid var(--control-line); border-radius: 9px; font-weight: 660; }
  .refresh:not(:disabled):hover, .close:hover { background: var(--sky); }
  .scope { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) minmax(0, 1fr); gap: 16px 18px; padding: 17px 20px; border: 1px solid var(--line); border-radius: 12px; background: var(--surface); }
  .scope label, .context { display: grid; gap: 6px; min-width: 0; align-content: start; }
  .scope label > span, .context span { font-size: 12px; font-weight: 690; }
  select, .search { width: 100%; min-width: 0; min-height: 42px; background: var(--surface); border: 1px solid var(--control-line); border-radius: 8px; padding: 8px 10px; }
  .context strong { padding: 9px 0; overflow-wrap: anywhere; }
  .notices { display: grid; gap: 8px; margin-top: 15px; }
  .notices p, .list-notes p { display: flex; align-items: start; gap: 8px; }
  .notices svg, .list-notes svg { flex: none; margin-top: 2px; }
  .notices p { border: 1px solid #755936; border-radius: 8px; padding: 10px 13px; color: var(--warn); background: var(--warn-bg); }
  .workspace { display: grid; align-items: start; gap: 18px; margin-top: 20px; }
  .workspace.inspecting { grid-template-columns: minmax(0, 1.65fr) minmax(310px, 1fr); }
  .inventory, .details, .scope-empty { border: 1px solid var(--line); border-radius: 12px; background: var(--surface); min-width: 0; }
  .inventory-heading, .detail-heading { align-items: start; padding: 20px; }
  .inventory-heading .eyebrow, .detail-heading .eyebrow { margin-bottom: 4px; }
  .modes { display: flex; gap: 3px; padding: 3px; background: var(--raised); border-radius: 9px; }
  .modes button { display: flex; align-items: center; gap: 6px; min-height: 36px; padding-inline: 8px; color: var(--muted); font-weight: 690; border: 1px solid transparent; background: transparent; border-radius: 7px; white-space: nowrap; }
  .modes button[aria-pressed="true"] { color: var(--blue); background: var(--surface); border-color: var(--control-line); }
  .modes button span { min-width: 17px; padding-inline: 3px; background: var(--sky); border-radius: 8px; text-align: center; font-size: 11px; }
  .summary, .keys { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 12px; margin: 0 20px 12px; color: var(--muted); }
  .summary > span { padding: 3px 8px; border-radius: 5px; background: var(--raised); }
  .keys { display: block; font-size: 12px; line-height: 2; }
  kbd { margin-left: 6px; padding: 0 3px; border: 1px solid var(--line); border-radius: 4px; }
  kbd:first-child { margin-left: 0; }
  .filters { display: flex; align-items: center; gap: 10px; padding: 0 20px 16px; }
  .kind-select { width: min(180px, 45%); }
  .search { display: flex; align-items: center; gap: 8px; padding-block: 0; color: var(--muted); }
  .search svg { flex: none; }
  .search input { width: 100%; min-width: 0; border: 0; min-height: 40px; background: transparent; color: var(--ink); }
  .search input::placeholder { color: var(--muted); }
  .search:focus-within { outline: 2px solid var(--blue); outline-offset: 2px; }
  .search input:focus { outline: 0; }
  .list-notes { display: grid; gap: 4px; margin: 0 20px 14px; padding: 9px 11px; border-radius: 7px; background: var(--warn-bg); color: var(--warn); font-size: 12px; }
  .resources, .relations, .observations { margin: 0; padding: 0; list-style: none; }
  .resource-row, .resource-labels { display: grid; grid-template-columns: minmax(0, 1fr) minmax(86px, .32fr) minmax(90px, .32fr) 18px; align-items: center; gap: 12px; width: 100%; padding: 6px 20px; text-align: start; }
  .resource-labels { background: var(--raised); color: var(--muted); font-size: 11px; text-transform: uppercase; letter-spacing: .07em; font-weight: 740; }
  .resource-row { min-height: 39px; background: var(--surface); border: 0; border-bottom: 1px solid var(--line); }
  .resource-row:hover, .resource-row.chosen { background: var(--sky); }
  .resource-row:focus-visible { outline-offset: -3px; }
  .name { display: flex; align-items: center; gap: 9px; min-width: 0; }
  .name strong, .resource-row .badge, .relation span, .observations { overflow-wrap: anywhere; min-width: 0; }
  .resource-icon, .empty-icon { flex: none; display: grid; place-items: center; background: var(--sky); color: var(--blue); border-radius: 8px; width: 30px; height: 30px; }
  .kind, .arrow, .row-status small { color: var(--muted); font-size: 12px; overflow-wrap: anywhere; }
  .kind small, .row-status small { display: block; }
  .inventory-footer { padding: 11px 20px; color: var(--muted); font-size: 12px; }
  .empty { display: grid; justify-items: center; gap: 5px; padding: 38px 16px; text-align: center; }
  .scope-empty { margin-top: 20px; }
  .empty-icon { width: 44px; height: 44px; margin-bottom: 6px; }
  .detail-heading { border-bottom: 1px solid var(--line); }
  .detail-heading div { min-width: 0; }
  .close { display: grid; place-items: center; flex: none; width: 38px; height: 38px; background: var(--surface); border: 1px solid var(--control-line); border-radius: 8px; }
  .detail-content { display: grid; gap: 16px; padding: 18px 20px 20px; }
  .detail-status { display: flex; align-items: center; gap: 10px; color: var(--muted); overflow-wrap: anywhere; }
  .detail-status > span { min-width: 0; }
  .detail-section { border-top: 1px solid var(--line); padding-top: 13px; }
  dl { display: grid; grid-template-columns: minmax(90px, .8fr) minmax(0, 1fr); gap: 6px 12px; margin: 0; font-size: 13px; }
  dt { color: var(--muted); overflow-wrap: anywhere; }
  dd { margin: 0; overflow-wrap: anywhere; }
  .detail-note { color: var(--muted); font-size: 12px; }
  .detail-section .detail-note { margin-top: 8px; }
  .relations, .observations { display: grid; gap: 6px; }
  .relations li, .observations li { padding: 6px 9px; border: 1px solid var(--line); border-radius: 6px; overflow-wrap: anywhere; }
  .relations li:has(button) { padding: 0; }
  .relation { width: 100%; display: flex; justify-content: space-between; text-align: start; align-items: center; gap: 8px; background: var(--surface); border: 0; border-radius: 6px; padding: 6px 9px; color: var(--blue); font-weight: 620; }
  .relation:hover { background: var(--sky); }
  .relation svg { flex: none; }
  .observations strong, .observations span, .relations small { display: block; }
  .observations span, .relations small { color: var(--muted); font-size: 12px; font-weight: 400; }

  @media (max-width: 1020px) {
    .workspace.inspecting .inventory-heading { flex-wrap: wrap; }
  }
  @media (max-width: 760px) {
    .workspace.inspecting { grid-template-columns: minmax(0, 1fr); }
    .details { grid-row: 1; }
  }
  @media (max-width: 490px) {
    .wide { display: none; }
    .brand { gap: 7px; }
    .bar-inner { min-height: 55px; }
    .intro { flex-wrap: wrap; gap: 12px; }
    .intro, .workspace { margin-bottom: 14px; }
    .scope { grid-template-columns: repeat(2, minmax(0, 1fr)); padding: 12px; gap: 10px; }
    .context { grid-column: 1 / -1; display: flex; align-items: center; gap: 8px; }
    .context strong { padding: 0; }
    .inventory-heading { flex-wrap: wrap; }
    .inventory-heading, .detail-heading, .detail-content { padding: 14px; }
    .filters { padding: 0 14px 12px; }
    .list-notes { margin-inline: 14px; }
    .resource-labels { display: none; }
    .resource-row { grid-template-columns: 1fr auto 14px; padding: 9px 12px; gap: 1px 7px; }
    .resource-row .name { grid-column: 1; grid-row: 1; }
    .resource-row .kind { grid-column: 1; grid-row: 2; margin-left: 39px; }
    .resource-row .row-status { grid-column: 2; grid-row: 1 / 3; max-width: 100px; }
    .resource-row .arrow { grid-column: 3; grid-row: 1 / 3; }
  }
</style>
