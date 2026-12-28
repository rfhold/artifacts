<script>
  import { onDestroy, untrack } from 'svelte'
  import { issue, kindLabel } from './explorer.js'
  import {
    clusterResource, dataOf, href, instant, itemsOf, partial, readStatus, routeLink, time, title,
  } from './status.js'
  import Facts from './Facts.svelte'
  import Freshness from './Freshness.svelte'
  import HistoryChart from './HistoryChart.svelte'

  let { result, route, cluster, visible, minutes, end, cursor, now, manualRevision, revoke, pin, setCursor } = $props()
  let resource = $derived(result?.object ?? result?.resource ?? result?.summary ?? result)
  let replaced = $derived(Boolean(route.uid && resource?.uid && route.uid !== resource.uid))
  let matches = $derived(resource && resource.name === route.name && resource.namespace === route.namespace &&
    (!route.uid || resource.uid === route.uid) && (!resource.cluster || resource.cluster === cluster))
  let containers = $derived(matches ? itemsOf(resource.container_statuses ?? resource.containers)
    .map(item => typeof item === 'string' ? item : item.name).filter(Boolean) : [])
  let logContainer = $state('')
  let instance = $state('current')
  let logBusy = $state(false)
  let log = $state(null)
  let logError = $state('')
  let activity = $state(null)
  let activityError = $state(false)
  let relations = $state(null)
  let relationError = $state(false)
  let metricBundle = $state('')
  let series = $state(null)
  let seriesError = $state(false)
  let logRequest
  let pod = $derived(matches && route.kind === 'pod' ? resource : null)
  let node = $derived(resource?.node ?? resource?.node_name ?? resource?.details?.node_name ?? resource?.details?.node)
  let events = $derived(itemsOf(activity, 'events', 'activity').slice().sort((a, b) =>
    (instant(b.timestamp ?? b.observed_at ?? b.last_timestamp) ?? 0) - (instant(a.timestamp ?? a.observed_at ?? a.last_timestamp) ?? 0)))
  const eventTime = event => instant(event.timestamp ?? event.observed_at ?? event.last_timestamp)
  let nearest = $derived(cursor == null ? null : events.find(event => eventTime(event) != null && eventTime(event) <= cursor))

  function clearLog() {
    logRequest?.abort()
    logBusy = false
    log = null
    logError = ''
  }
  onDestroy(clearLog)
  $effect(() => {
    route.uid
    route.name
    route.namespace
    cluster
    visible
    untrack(() => {
      clearLog()
      logContainer = ''
      instance = 'current'
      metricBundle = ''
    })
  })

  $effect(() => {
    manualRevision
    if (!visible || !pod || !metricBundle) return
    const controller = new AbortController()
    series = null
    seriesError = false
    readStatus(clusterResource(cluster, 'series'), {
      bundle: metricBundle, pod: { namespace: pod.namespace, name: pod.name },
      minutes, ...(end != null ? { end } : {}),
    }, controller.signal).then(result => {
      if (!controller.signal.aborted) series = {
        ...result,
        series: result.series?.filter(item => item.labels?.pod === pod.name && item.labels?.namespace === pod.namespace) ?? [],
      }
    }).catch(error => {
      if (controller.signal.aborted) return
      const code = issue(error)
      if (code === 'access' || code === 'unavailable') revoke(code)
      else seriesError = true
    })
    return () => controller.abort()
  })

  $effect(() => {
    manualRevision
    if (!visible || !matches || !resource.uid) return
    const controller = new AbortController()
    activity = null
    activityError = false
    readStatus(clusterResource(cluster, 'activity'), {
      namespace: route.namespace, uid: resource.uid,
      minutes, ...(end != null ? { end } : {}),
    }, controller.signal).then(value => {
      if (!controller.signal.aborted) activity = value
    }).catch(error => {
      if (controller.signal.aborted) return
      const code = issue(error)
      if (code === 'access' || code === 'unavailable') revoke(code)
      else activityError = true
    })
    return () => controller.abort()
  })

  $effect(() => {
    manualRevision
    if (!visible || !pod?.uid || result.claims || result.services) return
    const controller = new AbortController()
    relations = null
    relationError = false
    readStatus(clusterResource(cluster, 'objects', 'pod', route.namespace, route.name, 'relations'), {
      uid: pod.uid,
    }, controller.signal).then(value => {
      if (!controller.signal.aborted) relations = dataOf(value)
    }).catch(error => {
      if (controller.signal.aborted) return
      const code = issue(error)
      if (code === 'access' || code === 'unavailable') revoke(code)
      else relationError = true
    })
    return () => controller.abort()
  })

  async function fetchLog() {
    const uid = pod?.uid
    const container = logContainer || containers[0]
    if (!uid || !container || !visible) return
    clearLog()
    const controller = new AbortController()
    logRequest = controller
    logBusy = true
    const { signal } = controller
    try {
      const data = dataOf(await readStatus(clusterResource(cluster, 'pods', route.namespace, route.name, 'logs'), {
        pod_uid: uid, container, instance, tail_lines: 100, max_bytes: 32768,
      }, signal))
      if (signal.aborted) return
      if (data?.pod_uid !== uid || data.container !== container || data.instance !== instance) {
        logError = 'The log response does not match this exact Pod and container instance.'
      } else if (typeof data.text === 'string') log = data
      else logError = 'The log response did not contain a text tail.'
    } catch (error) {
      if (signal.aborted) return
      const code = issue(error)
      if (code === 'access' || code === 'unavailable') revoke(code)
      else logError = 'No log tail is available for this Pod and container instance.'
    } finally {
      if (!signal.aborted) logBusy = false
    }
  }
</script>

{#if replaced}
  <p class="ce-notice" role="status">A new object replaced this UID. Select the new row to inspect it.</p>
{:else if matches}
  <p class="ce-fresh">{kindLabel(route.kind)} · {route.namespace} · current Kubernetes snapshot</p>
  {#if typeof node === 'string'}<a href={routeLink(href('nodes', cluster, node))}>Open node {node}</a>{/if}
  <Facts value={resource} {cluster} fields={['status','created_at','api_version','details','conditions','container_statuses']} />
  <h3>Current relationships</h3>
  <p class="ce-fresh">These relationships reflect the current Kubernetes snapshot.</p>
  <Facts value={{
    owners: result.owners ?? resource.owner_chain ?? resource.owner_references?.map(ref => ({ ...ref, namespace: resource.namespace })),
    dependents: result.children ?? result.dependents,
    node: result.node,
    claims: result.claims ?? relations?.claims ?? result.volumes,
    services: result.services ?? relations?.services?.map(service => ({ kind: 'service', ...service })) ?? result.traffic,
    related: result.related ?? result.relationships,
  }} {cluster} />
  {#if result.children_coverage?.truncated}
    <p class="ce-fresh">Child workload coverage: {title(result.children_coverage.state ?? 'unknown')}.</p>
  {/if}
  {#if result.autoscalers}
    <h3>Horizontal Pod Autoscalers</h3>
    <Facts value={result.autoscalers} {cluster} />
  {/if}
  {#if result.namespace_disruption_budgets}
    <h3>Pod Disruption Budgets in this namespace</h3>
    <p class="ce-fresh">These budgets may apply to other workloads in the namespace.</p>
    <Facts value={result.namespace_disruption_budgets} {cluster} />
  {/if}
  {#if relationError}<p class="ce-fresh">Additional storage and service relationships are unavailable.</p>{/if}
  {#if relations && [relations.storage_state, relations.traffic_state].some(state => state !== 'current')}
    <p class="ce-fresh">Storage: {title(relations.storage_state ?? 'unknown')} · Services: {title(relations.traffic_state ?? 'unknown')}</p>
  {/if}

  <h3>Resource use</h3>
  {#if Array.isArray(dataOf(result.metrics)?.series)}
    <Freshness value={result.metrics} subject="Current usage metrics" />
    <p class="ce-fresh">This snapshot uses the provider’s own interval.</p>
    <HistoryChart result={result.metrics} bundle="workload resources" {minutes} {now} {cursor} {setCursor} {pin} />
  {:else if result.metrics || result.resources}
    <Facts value={dataOf(result.metrics ?? result.resources)} {cluster} />
  {:else if pod}
    <p class="ce-fresh">History matches the Pod by namespace and name. Samples may include an earlier Pod with the same name.</p>
    <div class="ce-actions">
      <button type="button" aria-pressed={metricBundle === 'pod_cpu'} onclick={() => { metricBundle = 'pod_cpu' }}>Read Pod CPU</button>
      <button type="button" aria-pressed={metricBundle === 'pod_memory'} onclick={() => { metricBundle = 'pod_memory' }}>Read Pod memory</button>
      <button type="button" aria-pressed={metricBundle === 'pod_throttle'} onclick={() => { metricBundle = 'pod_throttle' }}>Read Pod CPU throttling</button>
    </div>
    {#if seriesError}<p role="status">Pod history is unavailable.</p>
    {:else if metricBundle}
      <HistoryChart result={series} bundle={metricBundle} {minutes} {now} {end} {cursor} {setCursor} {pin} />
      {#if series && !series.series.length}<p class="ce-fresh">No samples for this Pod name in the selected window.</p>{/if}
    {/if}
  {:else}
    <p class="ce-fresh">No resource use sample for this identity.</p>
  {/if}

  <h3>Kubernetes Events and activity</h3>
  <p class="ce-fresh">{end == null ? 'Live window' : `Window ends ${time(end)}`} · Kubernetes retains recent Events only.</p>
  {#if activityError}<p role="status">Activity is unavailable.</p>
  {:else if activity}
    {#if partial(activity)}<p class="ce-fresh">Activity coverage is partial.</p>{/if}
    {#if activity.earliest_observed}<p class="ce-fresh">Earliest source Event: {time(activity.earliest_observed)}.</p>{/if}
    <ul class="ce-links">
      {#each events as event}
        {@const at = event.timestamp ?? event.observed_at ?? event.last_timestamp}
        <li class:ce-at-cursor={nearest === event}>
          {#if nearest === event}<small>Latest available event at or before cursor</small>{/if}
          <strong>{event.reason ?? title(event.type ?? event.kind ?? 'Event')}</strong>
          <small>{time(at)}{event.type ? ` · ${event.type}` : ''}{event.count ? ` · ${event.count} observations` : ''}</small>
          {#if event.message ?? event.note}<span>{event.message ?? event.note}</span>{/if}
          {#if at}<button type="button" onclick={() => pin(at)}>Pin event time</button>{/if}
        </li>
      {:else}<li>No observations in this available window.</li>{/each}
    </ul>
  {:else}<p class="ce-fresh">{resource.uid ? 'Read activity…' : 'The exact object UID is unavailable.'}</p>{/if}

  {#if pod}
    <h3>Container logs</h3>
    <p class="ce-fresh">On-demand tails for the current Pod UID. This request does not use the investigation time.</p>
    {#if pod.uid && containers.length}
      <div class="ce-controls">
        <label>Container
          <select value={logContainer || containers[0]} onchange={event => { clearLog(); logContainer = event.currentTarget.value }}>
            {#each containers as container}<option value={container}>{container}</option>{/each}
          </select>
        </label>
        <label>Container instance
          <select value={instance} onchange={event => { clearLog(); instance = event.currentTarget.value }}>
            <option value="current">Current</option><option value="previous">Previous</option>
          </select>
        </label>
        <button type="button" onclick={fetchLog} disabled={logBusy}>{logBusy ? 'Read log tail…' : 'Read log tail'}</button>
      </div>
      {#if logError}<p role="status">{logError}</p>{/if}
      {#if log}
        <p class="ce-fresh">{log.line_count ?? '—'} lines{log.truncated ? ' · Truncated' : ''}{log.redacted ? ' · Redacted' : ''}</p>
        <pre aria-label="Container log tail">{log.text || 'The requested log tail is empty.'}</pre>
        <button type="button" onclick={clearLog}>Clear log tail</button>
      {/if}
    {:else}<p class="ce-fresh">Exact Pod UID and container names are required for log access.</p>{/if}
  {/if}
{:else if result}
  <p class="ce-notice" role="status">The current snapshot lacks a matching object. Select a current row to continue.</p>
{/if}
