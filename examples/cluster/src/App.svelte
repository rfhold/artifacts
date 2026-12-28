<script>
  import { onMount, tick, untrack } from 'svelte'
  import { navigation } from 'shell:navigation'
  import 'shell:dot'
  import { issue, issueText } from './explorer.js'
  import {
    VIEWS, alertId, alertName, clusterResource, href, instant, itemsOf,
    parseRoute, readStatus, referenceRoute, routeLink, streamStatus, time,
  } from './status.js'
  import Fleet from './Fleet.svelte'
  import Explorer from './Explorer.svelte'
  import LegacyWorkloads from './LegacyWorkloads.svelte'
  import { mapLimit } from './investigation.js'
  import './status.css'

  let pathname = $state(navigation.current())
  let route = $derived(parseRoute(pathname))
  let visible = $state(false)
  let denied = $state('')
  let connection = $state('Connecting')
  let revision = $state(0)
  let buffered = $state(0)
  let manualRevision = $state(0)
  let snapshot = $state({})
  let search = $state('')
  let includeTopology = $state(false)
  let searchBox = $state()
  let searchResults = $state([])
  let searchState = $state('')
  let preferences = $state({})
  let minutes = $state(60)
  let end = $state(null)
  let cursor = $state(null)
  let now = $state(Math.floor(Date.now() / 1000))
  let overview = $derived(snapshot.overview?.data)
  let clusters = $derived(itemsOf(overview, 'clusters').filter(item => item?.name))
  let cluster = $derived(route.cluster ?? clusters[0]?.name)
  let cachedNames = $derived(clusters.map(item => item.name))
  let indexProbe = $state({})
  let legacyOnly = $state(false)
  let fallback = $derived(route.view === 'workloads' && (
    legacyOnly || indexProbe.error === 'missing' || (indexProbe.error === 'failed' && !indexProbe.data) ||
    (!cluster && snapshot.overview?.error && !snapshot.overview.data)))
  let awaitingIndex = $derived(route.view === 'workloads' && !fallback && !indexProbe.data)
  let streamAllowed = $derived(route.view !== 'unknown' && !fallback && !awaitingIndex)
  const positions = new Map()

  onMount(() => {
    function sync() {
      const next = document.visibilityState !== 'hidden'
      if (next && !visible) ++manualRevision
      visible = next
      now = Math.floor(Date.now() / 1000)
    }
    function reconnect(event) {
      if (document.visibilityState === 'hidden' || (event.type === 'pageshow' && !event.persisted)) return
      ++manualRevision
    }
    const off = navigation.subscribe(next => {
      if (next === pathname) return
      positions.set(pathname, window.scrollY)
      pathname = next
      search = ''
      tick().then(() => window.scrollTo(0, positions.get(next) ?? 0))
    })
    sync()
    document.addEventListener('visibilitychange', sync)
    window.addEventListener('online', reconnect)
    window.addEventListener('pageshow', reconnect)
    const clock = setInterval(() => {
      if (visible) now = Math.floor(Date.now() / 1000)
    }, 30000)
    return () => {
      off()
      clearInterval(clock)
      document.removeEventListener('visibilitychange', sync)
      window.removeEventListener('online', reconnect)
      window.removeEventListener('pageshow', reconnect)
    }
  })

  function revoke(code = 'access') {
    denied = code || 'access'
    snapshot = {}
    indexProbe = {}
    searchResults = []
    preferences = {}
    positions.clear()
    end = null
    buffered = 0
    cursor = null
  }

  function refresh() {
    denied = ''
    ++manualRevision
  }

  function shortcuts(event) {
    if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return
    if (event.key === '/' && searchBox && !fallback && !event.target.closest?.('input,select,textarea,[contenteditable]')) {
      event.preventDefault()
      searchBox?.focus()
    } else if (event.key === 'Escape' && search) {
      search = ''
      searchBox?.focus()
    }
  }

  function follow(event) {
    if (event.defaultPrevented || event.button || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return
    const link = event.target.closest?.('.ce a[href]')
    if (!link || link.target || link.hasAttribute('download')) return
    const root = new URL(navigation.href('/'))
    const url = new URL(link.href)
    if (url.origin !== root.origin || url.search !== root.search || !url.pathname.startsWith(root.pathname)) return
    const path = url.pathname.slice(root.pathname.length - 1) + url.hash
    if (path.startsWith('/#route=') || parseRoute(path).view === 'unknown') return
    event.preventDefault()
    navigation.push(path)
  }

  $effect(() => {
    manualRevision
    if (!visible || denied || !streamAllowed) return
    const controller = new AbortController()
    const last = new Map()
    let pending
    let gap = false
    const changes = new Map()
    connection = 'Connecting'
    const poll = setInterval(() => {
      if (connection.startsWith('Disconnected')) ++revision
    }, 45000)
    streamStatus(controller.signal, {
      update(data, active) {
        const scope = `${data?.section ?? 'all'}:${data?.cluster ?? ''}:${data?.kind ?? ''}`
        if (active || !data) {
          last.clear()
          gap = true
        }
        else if (data?.revision != null && data.revision === last.get(scope)) return
        last.set(scope, data?.revision)
        changes.set(scope, data)
        if (pending) return
        pending = setTimeout(() => {
          pending = null
          const relevant = [...changes.values()].some(change => {
            if (!change?.section) return true
            if (change.section === 'overview') return ['fleet', 'nodes', 'alerts'].includes(route.view)
            if (change.section !== 'inventory' || route.view !== 'workloads') return false
            return !change.cluster || (change.cluster === cluster && (!change.kind ||
              [preferences.workloads?.kind ?? 'pod', route.kind].includes(change.kind)))
          })
          changes.clear()
          if (relevant) {
            if (end != null && !gap) ++buffered
            else ++revision
          }
          gap = false
        }, 160)
      },
      connection: status => { connection = status },
      revoked: revoke,
    })
    return () => {
      clearTimeout(pending)
      clearInterval(poll)
      controller.abort()
    }
  })

  $effect(() => {
    const view = route.view
    manualRevision
    revision
    if (!visible || denied || view === 'unknown' || fallback) return
    const controller = new AbortController()
    readStatus('overview', null, controller.signal).then(data => {
      if (!controller.signal.aborted) snapshot.overview = { data, at: Date.now() }
    }).catch(error => {
      if (controller.signal.aborted) return
      const code = issue(error)
      if (code === 'access' || code === 'unavailable') revoke(code)
      else {
        if (code === 'missing' && view === 'workloads') legacyOnly = true
        snapshot.overview = { ...snapshot.overview, error: code }
      }
    })
    return () => controller.abort()
  })

  $effect(() => {
    const view = route.view
    const scope = cluster
    manualRevision
    if (!visible || denied || legacyOnly || view !== 'workloads' || !scope) return
    const controller = new AbortController()
    untrack(() => {
      if (indexProbe.cluster !== scope) indexProbe = { cluster: scope }
    })
    readStatus(clusterResource(scope, 'workloads', 'pod'), { limit: 50 }, controller.signal).then(data => {
      if (!controller.signal.aborted) indexProbe = { cluster: scope, data }
    }).catch(error => {
      if (controller.signal.aborted) return
      const code = issue(error)
      if (code === 'access' || code === 'unavailable') revoke(code)
      else {
        if (code === 'missing') legacyOnly = true
        indexProbe = { ...indexProbe, cluster: scope, error: code }
      }
    })
    return () => controller.abort()
  })

  $effect(() => {
    const query = search.trim()
    const topology = includeTopology
    const scopes = cachedNames.length ? cachedNames : route.cluster ? [route.cluster] : []
    if (denied || !visible || query.length < 2 || !scopes.length) {
      searchResults = []
      searchState = query.length >= 2 && !scopes.length ? 'Open Fleet to identify searchable clusters.' : ''
      return
    }
    const controller = new AbortController()
    searchResults = []
    searchState = 'Search in progress…'
    const start = setTimeout(async () => {
      const kinds = topology ? ['search', 'traffic', 'storage'] : ['search']
      const words = query.toLowerCase().split(/\s+/)
      const pages = await mapLimit(scopes.flatMap(scope => kinds.map(endpoint => () =>
        readStatus(clusterResource(scope, endpoint), endpoint === 'search' ? { query, limit: 20 } : null, controller.signal)
          .then(value => {
            const source = itemsOf(value, 'results')
            const matching = endpoint === 'search' ? source : source.filter(item => {
              const text = [scope, item.kind, item.name, item.namespace, item.hostname, ...(item.hostnames ?? [])]
                .join(' ').toLowerCase()
              return words.every(term => text.includes(term))
            })
            return { value, matches: matching.slice(0, 20).map(item => ({ item, cluster: scope, endpoint })) }
          }))), 4, controller.signal)
      if (controller.signal.aborted) return
      if (pages.some(page => page.status === 'rejected' && ['access', 'unavailable'].includes(issue(page.reason)))) {
        revoke('access')
        return
      }
      const successful = pages.filter(page => page.status === 'fulfilled' && page.value.value?.state !== 'denied')
      const matches = successful.flatMap(page => page.value.matches)
      searchResults = matches.slice(0, 120)
      const incomplete = successful.some(page => page.value.value?.truncated || page.value.value?.state === 'partial')
      searchState = `${searchResults.length} of ${matches.length} matches · ${successful.length}/${scopes.length * kinds.length} ${topology ? 'workload and topology indexes' : 'workload indexes'} · up to 20 matches per index${incomplete || successful.length < pages.length ? ' · Partial coverage' : ''}`
    }, 250)
    return () => {
      clearTimeout(start)
      controller.abort()
    }
  })

  function pin(value) {
    const parsed = instant(value)
    if (parsed == null) return
    end = Math.min(Math.floor(Date.now() / 1000), parsed + Math.floor(minutes * 30))
    cursor = parsed
  }

  function live() {
    cursor = null
    end = null
    buffered = 0
    now = Math.floor(Date.now() / 1000)
    ++revision
    ++manualRevision
  }

  const headings = {
    fleet: ['FLEET STATUS', 'Fleet', 'Current alerts, cluster capacity, and node pressure.'],
    nodes: ['HOST METRICS', 'Nodes', 'Compare CPU, memory, and sensors across your nodes.'],
    workloads: ['KUBERNETES INVENTORY', 'Workloads', 'Trace owners, resource use, and recent activity.'],
    services: ['TRAFFIC AND TLS', 'Services', 'Trace hostnames and routes to their current backends.'],
    storage: ['CAPACITY AND HEALTH', 'Storage', 'Inspect filesystems, claims, and known Ceph relationships.'],
    alerts: ['CURRENT AND RECENT', 'Alerts', 'Inspect active alerts and recent observations.'],
  }
</script>

<svelte:head><title>Cluster Explorer</title></svelte:head>
<svelte:window onkeydown={shortcuts} onclick={follow} />

<div class="ce" data-dot>
  <header class="ce-top">
    <div class="ce-shell ce-bar">
      <a class="ce-brand" href={routeLink('/')}>Cluster Explorer</a>
      <nav aria-label="Explorer">
        {#each ['fleet','workloads','alerts','nodes','services','storage'] as view}
          <a href={routeLink(href(view, view === 'workloads' ? route.cluster : undefined))}
            aria-current={route.view === view ? 'page' : undefined}>{VIEWS[view]}</a>
        {/each}
      </nav>
      {#if !fallback}<span class="ce-connection" role="status">{denied ? 'Access unavailable' : connection}</span>{/if}
    </div>
  </header>
  {#if denied}
    <main class="ce-shell ce-header">
      <p role="status">{issueText(denied, 'Homelab status')}</p>
      <button type="button" onclick={refresh}>Refresh access</button>
    </main>
  {:else}
    <main class="ce-shell">
      {#if route.view !== 'unknown' && !fallback}
        <section class="ce-search" aria-label="Fleet search">
          <label><span>Search the fleet index</span><input bind:this={searchBox} bind:value={search}
            type="search" placeholder="Cluster, namespace, object, hostname, or claim" aria-keyshortcuts="/" /></label>
          {#if search.trim().length >= 2}
            <div class="ce-search-results">
              <label class="ce-check"><input type="checkbox" bind:checked={includeTopology} /> Include hostnames and storage claims</label>
              <p role="status">{searchState}</p>
              <ul class="ce-links">
                {#each searchResults as { item, cluster: scope, endpoint }}
                  {@const target = item.reference ?? item.target ?? item}
                  {@const link = endpoint !== 'search' && item.id ? href(endpoint === 'traffic' ? 'services' : 'storage', scope, item.id) :
                    referenceRoute(target, scope) ?? (alertId(item) && item.labels ? href('alerts', alertId(item)) : null)}
                  <li>{#if link}<a href={routeLink(link)}>{item.name ?? target.name ?? alertName(item)}</a>
                    {:else}<strong>{item.name ?? target.name ?? scope}</strong>{/if}
                    <small>{[scope, target.namespace, target.kind].filter(Boolean).join(' / ')}</small>
                  </li>
                {/each}
              </ul>
            </div>
          {/if}
        </section>
      {/if}
      {#if headings[route.view] && !fallback}
        {@const [eyebrow, heading, description] = headings[route.view]}
        <div class="ce-header">
          <div><p class="ce-kicker">{eyebrow}</p><h1>{heading}</h1><p>{description}</p></div>
          <button type="button" onclick={refresh}>Refresh</button>
        </div>
      {/if}
      {#if !fallback && route.view !== 'unknown' && (['fleet','nodes','workloads','alerts'].includes(route.view) || end != null)}
        <section class="ce-time" aria-label="Investigation time">
          <label>Window
            <select value={minutes} onchange={event => {
              minutes = Number(event.currentTarget.value)
              if (end != null) pin(cursor)
            }}>
              <option value="15">15m</option><option value="60">1h</option>
              <option value="360">6h</option><option value="1440">24h</option>
            </select>
          </label>
          <button type="button" onclick={live} aria-pressed={end == null}>{end == null ? 'Live' : 'Return to live'}</button>
          {#if end != null}
            <span>History through {time(end)} · {buffered} updates pending</span>
            <p>Only metric series and Kubernetes events use this window. Inventory, relationships and current alerts show the latest snapshot.</p>
          {/if}
          {#if cursor != null}<span>Cursor {time(cursor)}</span>{/if}
          <label class="ce-timeline">Move cursor
            <input type="range" min={(end ?? now) - minutes * 60} max={end ?? now} step="1"
              value={cursor ?? end ?? now} aria-valuetext={time(cursor ?? end ?? now)}
              oninput={event => { cursor = event.currentTarget.valueAsNumber }} />
          </label>
          <button type="button" disabled={cursor == null} onclick={() => pin(cursor)}>Pin time</button>
        </section>
      {/if}
      {#if route.cluster && !fallback}
        <nav class="ce-trail" aria-label="Selection">
          <a href={routeLink('/')}>Fleet</a>
          <a href={routeLink(href('nodes', cluster))}>{cluster}</a>
          {#if route.namespace}<a href={routeLink(href('workloads', cluster, 'namespace', route.namespace))}>{route.namespace}</a>{/if}
          {#if route.name || route.id}<strong>{route.name ?? route.id}</strong>{/if}
        </nav>
      {/if}
      {#if route.view === 'fleet'}
        <Fleet page={snapshot.overview} {now} {visible} {manualRevision} {revision} {minutes} {end} {cursor} {pin} {revoke}
          setCursor={value => { cursor = value }} />
      {:else if route.view === 'unknown'}
        <div class="ce-header"><div><h1>Page unavailable</h1><p>This Cluster Explorer link is invalid.</p><a href={routeLink('/')}>Return to Fleet</a></div></div>
      {:else if awaitingIndex}
        <p class="ce-notice" role="status">{snapshot.overview?.data && !cluster ? 'No clusters in the current view.' : 'Read the workload index…'}</p>
      {:else if fallback}
        <LegacyWorkloads {route} foreground={visible} {revoke} />
      {:else}
        {#key JSON.stringify([route.view, route.cluster])}
        <Explorer {route} {cluster} {clusters} {visible} {revision} {manualRevision} {preferences}
          seed={indexProbe.cluster === cluster ? indexProbe.data : null} {now} {minutes} {end} {cursor}
          setCursor={value => { cursor = value }} {pin} {revoke} />
        {/key}
      {/if}
    </main>
  {/if}
</div>
