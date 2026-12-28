<script>
  import AlertGroups from './AlertGroups.svelte'
  import Freshness from './Freshness.svelte'
  import HistoryChart from './HistoryChart.svelte'
  import { issue } from './explorer.js'
  import { orderedClusters, tiles } from './investigation.js'
  import { Segmented } from 'shell:controls'
  import { alertCluster, clusterResource, dataOf, href, itemsOf, measure, partial, readStatus, routeLink, time, title } from './status.js'

  let { page, now, visible, manualRevision, revision, minutes, end, cursor, setCursor, pin, revoke } = $props()
  let sort = $state('name')
  let direction = $state(1)
  let offset = $state(0)
  let mode = $state('Map')
  let batch = $derived(tiles(orderedClusters(clusters, sort, direction), offset, 12))
  let trend = $state(null)
  let series = $state(null)
  let seriesError = $state(false)
  let clusters = $derived(itemsOf(page?.data, 'clusters'))
  let alerts = $derived(page?.data?.alerts)
  let active = $derived(itemsOf(alerts))
  let unassigned = $derived(active.filter(alert => !clusters.some(cluster => cluster.name === alertCluster(alert))))
  let unassignedCount = $derived(Object.entries(dataOf(alerts)?.counts ?? {}).reduce((count, [scope, value]) =>
    clusters.some(cluster => cluster.name === scope) ? count : count + (Number.isFinite(value) ? value : 0), 0))
  const schedulerQueues = ['active', 'backoff', 'unschedulable', 'gated']

  $effect(() => {
    manualRevision
    if (end == null) revision
    if (!visible || !trend) return
    const controller = new AbortController()
    series = null
    seriesError = false
    readStatus(clusterResource(trend.cluster, 'series'), { bundle: trend.bundle, minutes, ...(end == null ? {} : { end }) }, controller.signal)
      .then(result => { if (!controller.signal.aborted) series = result })
      .catch(error => {
        if (controller.signal.aborted) return
        const code = issue(error)
        if (code === 'access' || code === 'unavailable') revoke(code)
        else seriesError = true
      })
    return () => controller.abort()
  })

  function worst(nodes, key) {
    const value = node => typeof node[key] === 'number' ? node[key] : node[key]?.value
    return nodes.filter(node => Number.isFinite(value(node))).sort((a, b) => value(b) - value(a))[0]
  }

  function readiness(cluster) {
    const nodes = itemsOf(cluster.kubernetes, 'nodes')
    const ready = nodes.filter(node => node.ready === true || node.status === 'Ready' ||
      node.conditions?.some(condition => condition.condition_type === 'Ready' && condition.status === 'True')).length
    return nodes.length ? `${ready}/${nodes.length} Ready${partial(cluster.kubernetes) ? ' in this sample' : ''}` : 'No readiness sample'
  }
</script>

{#if page?.error}
  <p class="ce-notice" role="status">{page.data ? `Fleet refresh failed. Last response: ${time(page.at / 1000)}.` : 'Fleet status is unavailable.'}
    <a href={routeLink(href('workloads'))}>Open Workloads</a></p>
{:else if !page?.data}
  <p class="ce-notice" role="status">Read fleet status…</p>
{/if}

{#if page?.data}
  <section aria-labelledby="fleet-alerts">
    <div class="ce-section-head"><h2 id="fleet-alerts">Current impact</h2><a href={routeLink('/alerts')}>Open Alerts</a></div>
    <Freshness value={alerts} subject="Grafana alerts" />
    {#if active.length}
      <AlertGroups alerts={active} {now} />
    {:else if dataOf(alerts)}
      <p>{partial(alerts) ? 'No active instances in this partial sample.' : 'No active instances in the current sample.'}</p>
    {/if}
  </section>
  <section aria-labelledby="fleet-clusters">
    <div class="ce-section-head"><h2 id="fleet-clusters">Cluster comparison</h2>
      <Segmented label="Cluster layout" options={['Map', 'List'].map(value => ({ value, label: value }))}
        value={mode} onChange={value => { mode = value }} />
    </div>
    <div class="ce-fleet-order">
      <label>Sort clusters
        <select bind:value={sort} onchange={() => { offset = 0 }}>
          <option value="name">Name</option><option value="memory">Memory</option><option value="cpu">CPU</option>
        </select>
      </label>
      <button onclick={() => { direction *= -1; offset = 0 }}>{direction > 0 ? 'Ascending' : 'Descending'}</button>
      {#if clusters.length > 12}
        <button disabled={!batch.start} onclick={() => { offset = batch.start - 12 }}>Previous</button>
        <span>{batch.start + 1}–{batch.start + batch.items.length} of {clusters.length}</span>
        <button disabled={!batch.more} onclick={() => { offset = batch.start + 12 }}>Next</button>
      {/if}
    </div>
    <div class="ce-cards" class:ce-list={mode === 'List'}>
      {#each batch.items as cluster (cluster.name)}
        {@const metrics = dataOf(cluster.metrics)}
        {@const controlPlane = dataOf(cluster.control_plane)}
        {@const latency = controlPlane?.api_request_p95_seconds}
        {@const nodes = itemsOf(cluster.metrics, 'nodes')}
        {@const memory = worst(nodes, 'memory')}
        {@const cpu = worst(nodes, 'cpu')}
        {@const activeCount = dataOf(alerts)?.counts?.[cluster.name]}
        {@const count = activeCount ?? active.filter(alert => alertCluster(alert) === cluster.name).length}
        <article class="ce-card">
          <div class="ce-section-head"><h3><a href={routeLink(href('nodes', cluster.name))}>{cluster.name}</a></h3><span>{dataOf(alerts) ? `${count}${partial(alerts) ? '+' : ''} ${activeCount == null ? '' : 'active unsuppressed '}alert instances` : 'Alert count unavailable'}</span></div>
          {#if mode === 'Map' && nodes.length}
            <div class="ce-nodes" aria-label={`${cluster.name} nodes`}>
              {#each nodes.filter(node => node.name).slice(0, 24) as node}
                <a href={routeLink(href('nodes', cluster.name, node.name))}>
                  <strong>{node.name}</strong><small>CPU {measure(node.cpu, metrics?.units?.cpu ?? '%')}</small>
                </a>
              {/each}
              {#if nodes.length > 24}<a href={routeLink(href('nodes', cluster.name))}>All nodes</a>{/if}
            </div>
          {/if}
          <dl class="ce-facts">
            <dt>Node readiness</dt><dd>{readiness(cluster)}</dd>
            <dt>Weighted memory</dt><dd>{measure(metrics?.memory, metrics?.units?.memory ?? '%')}</dd>
            <dt>Highest memory</dt><dd>{#if memory}<a href={routeLink(href('nodes', cluster.name, memory.name))}>{memory.name}</a> · {measure(memory.memory, metrics?.units?.memory ?? '%')}{:else}—{/if}</dd>
            <dt>Weighted CPU</dt><dd>{measure(metrics?.cpu, metrics?.units?.cpu ?? '%')}</dd>
            <dt>Highest CPU</dt><dd>{#if cpu}<a href={routeLink(href('nodes', cluster.name, cpu.name))}>{cpu.name}</a> · {measure(cpu.cpu, metrics?.units?.cpu ?? '%')}{:else}—{/if}</dd>
            <dt>Capacity</dt><dd>{metrics?.capacity?.summary ?? '—'}</dd>
            <dt>Node pressure</dt><dd>{metrics?.pressure?.summary ?? measure(metrics?.pressure)}</dd>
            <dt>API request latency (p95)</dt>
            <dd>{Number.isFinite(latency) ? measure(latency * 1000, 'ms') : 'Unknown'}</dd>
            <dt>Scheduler pending Pods</dt>
            <dd>
              <dl class="ce-facts">
                {#each schedulerQueues as queue}
                  {@const pending = controlPlane?.scheduler_pending_pods?.[queue]}
                  <dt>{title(queue)}</dt><dd>{Number.isFinite(pending) ? measure(pending) : 'Unknown'}</dd>
                {/each}
              </dl>
            </dd>
          </dl>
          <Freshness value={cluster.metrics} subject="Metrics" />
          <Freshness value={cluster.kubernetes} subject="Kubernetes" />
          <Freshness value={cluster.control_plane} subject="Control plane" />
          <div class="ce-actions" aria-label={`${cluster.name} recent trends`}>
            {#each ['cpu', 'memory'] as bundle}
              {@const active = trend?.cluster === cluster.name && trend.bundle === bundle}
              <button type="button" aria-pressed={active}
                onclick={() => { trend = active ? null : { cluster: cluster.name, bundle } }}>
                {bundle === 'cpu' ? 'CPU' : 'Memory'} · {minutes}m
              </button>
            {/each}
          </div>
          {#if trend?.cluster === cluster.name}
            {#if seriesError}<p role="status">Recent trend is unavailable.</p>
            {:else}<HistoryChart result={series} bundle={trend.bundle} {minutes} {end} {now} {cursor} {setCursor} {pin} />{/if}
          {/if}
          <div class="ce-actions">
            {#each ['nodes', 'workloads', 'services', 'storage'] as view}
              <a href={routeLink(href(view, cluster.name))}>{view[0].toUpperCase() + view.slice(1)}</a>
            {/each}
          </div>
        </article>
      {:else}
        <p class="ce-notice">No clusters in this response.</p>
      {/each}
      {#if unassigned.length || unassignedCount}
        <article class="ce-card">
          <h3>Hosts without a cluster match</h3>
          <p>{unassignedCount || unassigned.length}{partial(alerts) ? '+' : ''} alert instances</p>
          <AlertGroups alerts={unassigned} {now} />
        </article>
      {/if}
    </div>
  </section>
{/if}
