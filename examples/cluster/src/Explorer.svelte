<script>
  import { tick, untrack } from 'svelte'
  import { navigation } from 'shell:navigation'
  import { Segmented } from 'shell:controls'
  import { cursorPage, tiles } from './investigation.js'
  import { issue, kindLabel, KINDS, KIND_NAMES } from './explorer.js'
  import {
    age, alertCluster, alertId, alertName, alertNode, alertStart, alertTarget,
    clusterResource, dataOf, href, itemsOf, measure, nextPage, NODE_BUNDLES,
    objectPath, partial, readStatus, referenceRoute, routeLink, severity, time, title,
  } from './status.js'
  import AlertGroups from './AlertGroups.svelte'
  import DeviceAlerts from './DeviceAlerts.svelte'
  import Facts from './Facts.svelte'
  import Freshness from './Freshness.svelte'
  import HistoryChart from './HistoryChart.svelte'
  import WorkloadDetail from './WorkloadDetail.svelte'

  let {
    route, cluster, clusters, visible, revision, manualRevision, seed,
    now, minutes, end, cursor, setCursor, pin, revoke, preferences,
  } = $props()
  let pages = $state({})
  let list = $state()
  let detailHeading = $state()
  let filterBox = $state()
  let scopeSelect = $state()
  let query = $derived(route.filter ?? preferences[route.view]?.query ?? '')
  let namespace = $derived(route.namespace ?? '')
  let kind = $derived(preferences.workloads?.kind ?? 'pod')
  let sort = $derived(preferences[route.view]?.sort ?? 'name')
  let sortReverse = $derived(preferences[route.view]?.reverse ?? false)
  let next = $state()
  let scope = $derived(JSON.stringify([route.view, cluster, query, namespace, kind, sort, sortReverse]))
  let pageCursor = $derived(cursorPage(next, scope))
  let offset = $state()
  let mode = $state('Map')
  let historyCursor = $state()
  let bundle = $state('memory')
  let metric = $state('memory')
  let lastAlert
  let detailOpen = $derived(Boolean(route.id || route.kind || route.episode))
  let listPath = $derived(namespace ? href('workloads', cluster, 'namespace', namespace) : href(route.view, cluster))
  let choices = $derived([...new Set([...clusters.map(item => item.name), cluster].filter(Boolean))])
  let allNodes = $derived(route.view === 'nodes' && !route.cluster && choices.length > 1)
  let page = $derived(allNodes ? {
    data: {
      items: clusters.flatMap(scope => itemsOf(scope.metrics, 'nodes').map(node => ({...node, cluster: scope.name}))),
      state: clusters.every(scope => scope.metrics?.state === 'current' && !partial(scope.metrics)) ? 'current' : 'partial',
    },
  } : pages.list)
  let detail = $derived(pages.detail)
  let result = $derived(dataOf(detail?.data)?.item ?? dataOf(detail?.data))
  let alerts = $derived(itemsOf(page?.data))
  let incident = $derived(result?.alert ?? result?.incident ?? result?.episode_record ??
    (result && typeof result === 'object' ? result : null) ?? alerts.find(item => alertId(item) === route.episode))
  let rows = $derived.by(() => {
    const source = itemsOf(page?.data, 'nodes', 'routes', 'volumes', 'entries')
    const term = query.trim().toLowerCase()
    const value = item => item[sort]?.value ?? item[sort] ?? item.details?.[sort]
    return source.filter(item => route.view === 'workloads' || !term || [
      item.name, item.namespace, item.hostname, ...(item.hostnames ?? []), item.claim, item.kind, item.id,
    ].filter(Boolean).join(' ').toLowerCase().includes(term)).sort((a, b) => {
      const x = value(a)
      const y = value(b)
      if (x == null || typeof x === 'object') return y == null || typeof y === 'object' ? 0 : 1
      if (y == null || typeof y === 'object') return -1
      const rank = typeof x === 'number' && typeof y === 'number' ? x - y : String(x).localeCompare(String(y))
      return sortReverse ? -rank : rank
    })
  })

  let batch = $derived(tiles(rows, cursorPage(offset, scope) ?? 0, 50))
  let mapView = $derived(['nodes', 'workloads'].includes(route.view))

  function preference(key, value) {
    preferences[route.view] = { ...preferences[route.view], [key]: value }
    if (key === 'query' && route.filter) navigation.replace(href(route.view, cluster))
    next = offset = undefined
  }

  function order(key, numeric = false) {
    const reverse = sort === key ? !sortReverse : numeric
    preference('sort', key)
    preference('reverse', reverse)
  }

  function load(slot, resource, input, options = {}) {
    const controller = new AbortController()
    const key = JSON.stringify([resource, input])
    untrack(() => {
      if (pages[slot]?.key !== key) pages[slot] = { key, data: options.seed }
    })
    ;(async () => {
      try {
        const data = await readStatus(resource, input, controller.signal)
        if (!controller.signal.aborted) {
          if (data?.state === 'denied') pages[slot] = { key, error: 'denied' }
          else pages[slot] = { key, data, at: Date.now() }
        }
      } catch (error) {
        if (controller.signal.aborted) return
        const code = issue(error)
        if (['access', 'unavailable'].includes(code)) revoke(code)
        else pages[slot] = { ...pages[slot], error: code }
      }
    })()
    return () => controller.abort()
  }

  $effect(() => {
    revision
    manualRevision
    if (!visible) return
    if (route.view === 'alerts') return load('list', 'alerts')
    if (!cluster) return
    if (route.view === 'nodes' && !allNodes) return load('list', clusterResource(cluster, 'nodes'))
    if (route.view === 'services') return load('list', clusterResource(cluster, 'traffic'))
    if (route.view === 'storage') return load('list', clusterResource(cluster, 'storage'))
    if (route.view === 'workloads') {
      const input = { limit: 50, ...(query.trim() ? { query: query.trim() } : {}),
        ...(namespace.trim() ? { namespace: namespace.trim() } : {}), ...(pageCursor ? { cursor: pageCursor } : {}) }
      input.sort = sort
      if (sortReverse) input.descending = true
      return load('list', clusterResource(cluster, 'workloads', kind), input,
        { seed: Object.keys(input).length === 2 && kind === 'pod' && sort === 'name' ? seed : null })
    }
  })

  $effect(() => {
    revision
    manualRevision
    if (!visible || route.view !== 'nodes' || !route.id || !cluster || result?.top_pods || result?.pods ||
      (metric === 'pod_memory' && end == null)) return
    return load('podUse', clusterResource(cluster, 'series'), { bundle: 'pod_memory', node: route.id, minutes: 15 })
  })

  $effect(() => {
    revision
    manualRevision
    const { view, id, episode, kind: targetKind, namespace: scope, name, uid } = route
    if (!visible || !detailOpen) {
      pages.detail = undefined
      return
    }
    if (view === 'alerts') return load('detail', `alerts/${encodeURIComponent(episode)}`)
    if (view === 'nodes') return load('detail', clusterResource(cluster, 'nodes', id))
    if (view === 'services') return load('detail', clusterResource(cluster, 'traffic', id))
    if (view === 'storage') return load('detail', clusterResource(cluster, 'storage', id))
    if (view === 'workloads') return load('detail', clusterResource(cluster, 'objects', targetKind, scope, name), uid ? { uid } : null)
  })

  $effect(() => {
    revision
    manualRevision
    if (visible && route.view === 'alerts') return load('history', 'alerts/history',
      historyCursor ? { cursor: historyCursor } : null)
  })

  $effect(() => {
    manualRevision
    if (end == null) revision
    if (!visible || route.view !== 'nodes' || !route.id || !cluster) return
    return load('series', clusterResource(cluster, 'series'), {
      bundle: metric, node: route.id, minutes, ...(end != null ? { end } : {}),
    })
  })

  $effect(() => {
    if (route.view !== 'alerts' || !route.episode) {
      lastAlert = undefined
      return
    }
    if (lastAlert === route.episode || !incident) return
    const start = alertStart(incident) ?? incident.timestamp ?? incident.observed_at
    if (!start) return
    lastAlert = route.episode
    untrack(() => { if (end == null) pin(start) })
  })

  $effect(() => {
    if (!detailOpen) return
    const key = route.id ?? route.episode ?? route.name
    if (key) tick().then(() => detailHeading?.focus({ preventScroll: true }))
  })

  function close() {
    navigation.push(listPath)
    tick().then(() => list?.querySelector('[aria-current="true"]')?.focus({ preventScroll: true }) ?? filterBox?.focus({ preventScroll: true }))
  }

  function shortcuts(event) {
    if (event.defaultPrevented || event.altKey || event.metaKey || event.ctrlKey) return
    if (event.key === 'Escape' && detailOpen) {
      event.preventDefault()
      close()
      return
    }
    if (event.target.closest?.('input,select,textarea,[contenteditable]')) return
    if (route.view === 'workloads' && ['p', 'w', 'n'].includes(event.key.toLowerCase())) {
      if (event.key.toLowerCase() === 'n') scopeSelect?.focus()
      else preference('kind', event.key.toLowerCase() === 'p' ? 'pod' : 'deployment')
      event.preventDefault()
    } else if (['ArrowDown', 'ArrowUp'].includes(event.key) &&
        (event.target === document.body || event.target.closest?.('.ce-data-row'))) {
      const links = [...(list?.querySelectorAll('.ce-data-row a') ?? [])]
      const index = links.indexOf(event.target)
      const next = index < 0 ? 0 : index + (event.key === 'ArrowDown' ? 1 : -1)
      if (links[next]) {
        links[next].focus()
        event.preventDefault()
      }
    }
  }

  function rowId(row) {
    return row.id ?? row.route_id ?? row.storage_id ?? row.name ?? row.hostname
  }
  function rowPath(row) {
    return route.view === 'workloads' ? objectPath(cluster, row) : rowId(row) ? href(route.view, row.cluster ?? cluster, rowId(row)) : null
  }
  function alertNodePath(alert) {
    const scope = alertCluster(alert)
    const node = alertNode(alert)
    return scope && node ? href('nodes', scope, node) : null
  }

  let podCandidates = $derived.by(() => {
    if (route.view !== 'nodes' || !route.id) return []
    const source = dataOf(metric === 'pod_memory' && end == null ? pages.series?.data : pages.podUse?.data)
    if (source?.node && source.node !== route.id) return []
    return (source?.series ?? []).flatMap(row => {
      const { pod, namespace, uid } = row.labels ?? {}
      const points = row.points ?? []
      const value = points.at(-1)?.[1]
      if (!pod || !namespace || !Number.isFinite(value)) return []
      return [{ pod, namespace, uid, value, unit: row.unit }]
    }).sort((a, b) => b.value - a.value).slice(0, 8)
  })
</script>

<svelte:window onkeydown={shortcuts} />

{#if !cluster && route.view !== 'alerts'}
  <p class="ce-notice">No cluster selected. <a href={routeLink('/')}>Open Fleet</a> to choose a cluster.</p>
{:else}
  <div class="ce-workspace" class:ce-inspecting={detailOpen}>
    <section class="ce-inventory" aria-label={route.view === 'alerts' ? 'Alert lists' : `${route.view} list`}>
      {#if route.view === 'alerts'}
        <section>
          <h2>Current alerts</h2>
          <Freshness value={page?.data} subject="Grafana" />
          {#if page?.error}<p role="status">Current alerts are unavailable. {page.data ? `Last response: ${time(page.at / 1000)}.` : ''}</p>{/if}
          {#if alerts.length}<AlertGroups {alerts} {now} />
          {:else if dataOf(page?.data)}<p>{partial(page.data) ? 'No instances in this partial sample.' : 'No instances in the current sample.'}</p>{/if}
        </section>
        <section>
          <h2>Recent incidents</h2>
          <p class="ce-fresh">Grafana observations only. A gap or missing observation does not establish a resolution time.</p>
          {#if pages.history?.error}<p role="status">Observed history is unavailable.</p>{/if}
          {#if pages.history?.data}
            {@const history = dataOf(pages.history.data)}
            {#if history?.gap || history?.truncated || history?.earliest_at}
              <p class="ce-notice">History coverage is limited.{history.earliest_at ? ` Earliest available: ${time(history.earliest_at)}.` : ''}</p>
            {/if}
            <ul class="ce-links">
              {#each itemsOf(history, 'transitions', 'episodes') as row}
                {@const id = row.episode ?? row.episode_id}
                <li>
                  {#if id}<a href={routeLink(href('alerts', id))}>{alertName(row) === 'Unnamed alert' ? 'Open incident' : alertName(row)}</a>
                  {:else}<strong>{title(row.transition ?? row.kind ?? row.state ?? 'Observation gap')}</strong>{/if}
                  <small>{title(row.transition ?? row.kind ?? row.state ?? 'Observed')} · {time(row.timestamp ?? row.observed_at)}</small>
                </li>
              {:else}<li>No observations in the available history.</li>{/each}
            </ul>
            <div class="ce-actions">
              {#if historyCursor}<button type="button" onclick={() => { historyCursor = undefined }}>Recent page</button>{/if}
              {#if nextPage(history)}<button type="button" onclick={() => { historyCursor = nextPage(history) }}>Older observations</button>{/if}
            </div>
          {/if}
        </section>
        {#if !detailOpen && pages.history?.data}
          <DeviceAlerts clusters={clusters.length ? clusters : [...new Set(alerts.map(alertCluster).filter(Boolean))].map(name => ({ name }))} {visible} {manualRevision} />
        {/if}
      {:else}
        <div class="ce-controls">
          <label>Cluster
            <select value={allNodes ? '' : cluster} onchange={event => {
              next = undefined
              navigation.push(href(route.view, event.currentTarget.value))
            }}>
              {#if route.view === 'nodes' && choices.length > 1}<option value="">All clusters</option>{/if}
              {#each choices as choice}<option value={choice}>{choice}</option>{/each}
            </select>
          </label>
          {#if route.view === 'workloads'}
            <label>Kind
              <select value={kind} onchange={event => preference('kind', event.currentTarget.value)}>
                {#each KIND_NAMES as choice}<option value={choice}>{KINDS[choice][1]}</option>{/each}
              </select>
            </label>
            <label>Namespace
              <input type="search" bind:this={scopeSelect} value={namespace} placeholder="All namespaces"
                onchange={event => {
                  const value = event.currentTarget.value.trim()
                  navigation.push(value ? href('workloads', cluster, 'namespace', value) : href('workloads', cluster))
                }} />
            </label>
          {/if}
          <label>Filter {route.view}
            <input type="search" bind:this={filterBox} value={query}
              oninput={event => route.view !== 'workloads' && preference('query', event.currentTarget.value)}
              onchange={event => preference('query', event.currentTarget.value)} />
          </label>
        </div>
        <Freshness value={page?.data} subject={route.view === 'nodes' ? 'Node metrics' : 'Index'} />
        {#if mapView}
          <div class="ce-section-head">
            <Segmented label="Inventory layout" options={['Map', 'List'].map(value => ({ value, label: value }))}
              value={mode} onChange={value => { mode = value }} />
            {#if route.view === 'workloads' && namespace}
              <a href={routeLink(href('workloads',cluster))}>All namespaces</a>
            {/if}
          </div>
        {/if}
        {#if page?.error}<p class="ce-notice" role="status">{page.error === 'denied' ? 'The source denied access to this view.' : 'Could not refresh this view.'} {page.data && page.at ? `Last response: ${time(page.at / 1000)}.` : ''}</p>
        {:else if !page?.data}<p role="status">Read the current view…</p>{/if}
        {#if page?.data?.cursor_reset}<p class="ce-fresh" role="status">The old page expired. These results start at the first page of a new snapshot.</p>{/if}
        {#if page?.data && !rows.length}
          <p>{partial(page.data) ? 'No rows in the available partial sample.' : 'No matching rows in this view.'}</p>
        {:else if rows.length}
          {@const units = dataOf(page.data)?.units ?? {}}
          {#if mapView && mode === 'Map'}
            <div class="ce-actions">
              {#each route.view === 'nodes' ? ['name','memory','cpu','temperature'] : ['name','namespace'] as key}
                <button aria-pressed={sort === key} onclick={() => order(key, !['name','namespace'].includes(key))}>
                  {key === 'cpu' ? 'CPU' : title(key)}{sort === key ? sortReverse ? ' ↓' : ' ↑' : ''}
                </button>
              {/each}
            </div>
            <div class="ce-nodes" bind:this={list}>
              {#each batch.items as row}
                {@const target = rowPath(row)}
                {@const node = row.node_name ?? row.details?.node_name ?? row.details?.node}
                <div class="ce-data-row">
                  {#if route.view === 'nodes'}
                    <small>{row.cluster ?? cluster}</small>
                  {:else if row.namespace}
                    <a class="ce-scope" href={routeLink(href('workloads',cluster,'namespace',row.namespace))}>{row.namespace}</a>
                  {/if}
                  {#if target}
                    <a aria-current={route.id && route.id === rowId(row) || route.kind && route.uid && route.uid === row.uid ? 'true' : undefined}
                      href={routeLink(target)}>{row.hostname ?? row.name ?? rowId(row)}</a>
                  {:else}<strong>{row.name ?? row.hostname ?? 'Unnamed entry'}</strong>{/if}
                  {#if route.view === 'nodes'}
                    <small>CPU {measure(row.cpu,units.cpu ?? '%')} · Memory {measure(row.memory,units.memory ?? '%')}</small>
                    {#if row.temperature != null}<small>{measure(row.temperature,units.temperature ?? '°C')}</small>{/if}
                  {:else}
                    <small>{row.state ?? row.status ?? 'No status'}</small>
                    {#if typeof node === 'string'}
                      <a class="ce-scope" href={routeLink(href('nodes',cluster,node))}>Node · {node}</a>
                    {/if}
                  {/if}
                </div>
              {/each}
            </div>
          {:else}
          <div class="ce-table-wrap" bind:this={list}>
            <table class="ce-table">
              <thead>
                <tr>
                  <th scope="col" aria-sort={sort === 'name' ? sortReverse ? 'descending' : 'ascending' : undefined}>
                    <button type="button" onclick={() => order('name')}>Name</button>
                  </th>
                  {#if route.view === 'nodes'}
                    {#if allNodes}<th scope="col">Cluster</th>{/if}
                    {#each ['cpu','memory','temperature'] as metric}
                      <th scope="col" aria-sort={sort === metric ? sortReverse ? 'descending' : 'ascending' : undefined}>
                        <button type="button" onclick={() => order(metric, true)}>{metric === 'cpu' ? 'CPU' : title(metric)}</button>
                      </th>
                    {/each}
                  {:else}
                    {#if route.view === 'workloads'}
                      <th scope="col" aria-sort={sort === 'namespace' ? sortReverse ? 'descending' : 'ascending' : undefined}>
                        <button onclick={() => order('namespace')}>Namespace</button>
                      </th>
                    {:else}<th scope="col">Scope</th>{/if}
                    <th scope="col">State</th>
                  {/if}
                </tr>
              </thead>
              <tbody>
                {#each batch.items as row}
                  {@const target = rowPath(row)}
                  <tr class="ce-data-row">
                    <td>{#if target}<a aria-current={(route.id && route.id === rowId(row)) || (route.kind && route.uid && route.uid === row.uid) ? 'true' : undefined}
                        href={routeLink(target)}>{row.hostname ?? row.name ?? rowId(row)}</a>
                      {:else}<strong>{row.name ?? row.hostname ?? 'Unnamed entry'}</strong>{/if}</td>
                    {#if route.view === 'nodes'}
                      {#if allNodes}<td>{row.cluster}</td>{/if}
                      <td>{measure(row.cpu, units.cpu ?? '%')}</td><td>{measure(row.memory, units.memory ?? '%')}</td>
                      <td>{row.temperature == null ? 'No sensor sample' : measure(row.temperature, units.temperature ?? '°C')}</td>
                    {:else}
                      <td>{#if row.namespace}<a href={routeLink(href('workloads',cluster,'namespace',row.namespace))}>{row.namespace}</a>
                        {:else}{row.node ?? row.kind ?? '—'}{/if}</td>
                      <td>{row.state ?? row.status ?? '—'}{row.details?.restarts ? ` · ${row.details.restarts} restarts` : ''}</td>
                    {/if}
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
          {/if}
          {#if rows.length > batch.items.length}
            <div class="ce-actions">
              <button disabled={!batch.start} onclick={() => { offset = { scope, cursor: batch.start - 50 } }}>Previous rows</button>
              <button disabled={!batch.more} onclick={() => { offset = { scope, cursor: batch.start + 50 } }}>More rows</button>
            </div>
          {/if}
          <p class="ce-fresh">Rows {batch.start + 1}–{batch.start + batch.items.length} of {rows.length} in this sample{partial(page.data) ? ' · Partial coverage' : ''}</p>
        {/if}
        {#if route.view === 'workloads' && (pageCursor || nextPage(page?.data))}
          <div class="ce-actions">
            {#if pageCursor}<button type="button" onclick={() => { next = offset = undefined }}>First page</button>{/if}
            {#if nextPage(page?.data)}<button type="button" onclick={() => { next = { scope, cursor: nextPage(page.data) }; offset = undefined }}>Next page</button>{/if}
          </div>
        {/if}
      {/if}
    </section>

    {#if detailOpen}
      <aside class="ce-detail" aria-labelledby="ce-detail-heading">
        <div class="ce-section-head">
          <h2 id="ce-detail-heading" tabindex="-1" bind:this={detailHeading}>{route.name ?? route.id ?? (incident ? alertName(incident) : 'Incident')}</h2>
          <button type="button" onclick={close} aria-keyshortcuts="Escape">Close details</button>
        </div>
        {#if detail?.error}
          <p class="ce-notice" role="status">{route.episode && !incident
            ? 'This incident is unavailable or its history has expired.'
            : `Could not read the exact detail.${detail.data ? ' The last response remains visible.' : ''}`}</p>
        {:else if !result && !incident}
          <p role="status">Read exact detail…</p>
        {/if}
        {#if route.view === 'nodes'}
          <h3>Current node snapshot</h3>
          <Freshness value={{ state: result?.metric_state, data: result?.metrics, observed_at: result?.observed_at }} subject="Node metrics" />
          <Facts value={dataOf(result?.metrics)} {cluster} />
          <Facts value={dataOf(result?.kubernetes)} {cluster} />
          <h3>Top Pod consumers</h3>
          <Facts value={{ top_pods: result?.top_pods ?? result?.pods, capacity: result?.capacity }} {cluster} />
          {#if !result?.top_pods && !result?.pods}
            {#if podCandidates.length}
              <p class="ce-fresh">Memory by Pod name. A current Pod link can refer to a different UID.</p>
              <ul class="ce-links">
                {#each podCandidates as item}
                  <li><a href={routeLink(objectPath(cluster, { kind: 'pod', namespace: item.namespace, name: item.pod, uid: item.uid }))}>{item.namespace}/{item.pod}</a>
                    <a href={routeLink(href('workloads',cluster,'namespace',item.namespace))}>Namespace · {item.namespace}</a>
                    <small>{measure(item.value, item.unit)}</small></li>
                {/each}
              </ul>
            {:else}
              <p class="ce-fresh">{pages.podUse?.data || pages.podUse?.error || metric === 'pod_memory' ? 'No Pod memory sample for this node.' : 'Read Pod memory samples…'}</p>
            {/if}
          {/if}
          <div class="ce-actions" aria-label="Node metric history">
            {#each Object.keys(NODE_BUNDLES) as choice}
              <button type="button" aria-pressed={bundle === choice} onclick={() => { bundle = choice; metric = NODE_BUNDLES[choice][0] }}>
                {choice === 'cpu' ? 'CPU' : title(choice)}
              </button>
            {/each}
          </div>
          <label class="ce-metric-select">Metric
            <select bind:value={metric}>
              {#each NODE_BUNDLES[bundle] as choice}<option value={choice}>{title(choice)}</option>{/each}
            </select>
          </label>
          {#if pages.series?.error}<p class="ce-notice" role="status">This metric history is unavailable.</p>{/if}
          <HistoryChart result={pages.series?.data} bundle={metric} {minutes} {now} {end} {cursor} {setCursor} {pin} />
        {:else if route.view === 'alerts' && incident}
          {@const nodePath = alertNodePath(incident)}
          {@const scope = alertCluster(incident)}
          <p><span class="ce-severity" data-severity={severity(incident)}>{title(severity(incident))}</span> {title(incident.state ?? 'observed')} · {age(alertStart(incident), now)}</p>
          <dl class="ce-facts">
            <dt>Target</dt><dd>{alertTarget(incident)}</dd>
            <dt>Cluster</dt><dd>{scope || 'No cluster match'}</dd>
            <dt>Onset</dt><dd>{time(alertStart(incident))}</dd>
            <dt>Suppression</dt><dd>{incident.silenced ? 'Silenced' : incident.inhibited ? 'Inhibited' : 'No suppression reported'}</dd>
          </dl>
          {#if nodePath}<a href={routeLink(nodePath)}>Open {alertNode(incident)} metrics</a>{/if}
          {#if alertStart(incident)}<button type="button" onclick={() => pin(alertStart(incident))}>Pin onset</button>{/if}
          <Facts value={{ ...incident, transitions: result?.transitions ?? incident.transitions ??
            itemsOf(pages.history?.data, 'transitions').filter(row => row.episode === route.episode) }} cluster={scope}
            fields={['labels','target','related','transitions','gap','earliest_at','last_observed_at']} />
          {#if scope && incident.labels?.namespace && incident.labels?.deployment}
            <a href={routeLink(objectPath(scope, { kind: 'deployment', namespace: incident.labels.namespace, name: incident.labels.deployment }))}>Current Deployment by name</a>
          {/if}
          {#if scope && incident.labels?.namespace && incident.labels?.pod}
            <a href={routeLink(objectPath(scope, { kind: 'pod', namespace: incident.labels.namespace, name: incident.labels.pod }))}>Current Pod by name</a>
          {/if}
          {#if scope && incident.labels?.service}
            <a href={routeLink(`${href('services', scope)}#filter=${encodeURIComponent(incident.labels.service)}`)}>Find current service by label</a>
          {/if}
          {#if scope && incident.labels?.persistentvolumeclaim}
            <a href={routeLink(`${href('storage', scope)}#filter=${encodeURIComponent(incident.labels.persistentvolumeclaim)}`)}>Find current claim by label</a>
          {/if}
        {:else if route.view === 'workloads'}
          <WorkloadDetail {result} {route} {cluster} {visible} {minutes} {end} {cursor} {now} {manualRevision} {revoke} {pin} {setCursor} />
        {:else if result}
          <Freshness value={detail?.data} subject="Current relationships" />
          {#if result.truncated}<p class="ce-notice">Some relationships or details fall outside this bounded response.</p>{/if}
          <Facts value={result} {cluster} />
          {#if route.view === 'storage'}<p class="ce-fresh">A storage class alone does not establish pool or device placement.</p>{/if}
          {#if route.view === 'services'}<p class="ce-fresh">A TLS probe does not establish HTTP reachability. Backend traffic is not a per-host request count.</p>{/if}
        {/if}
      </aside>
    {/if}
  </div>
{/if}
