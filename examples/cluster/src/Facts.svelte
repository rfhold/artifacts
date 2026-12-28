<script>
  import { measure, referenceRoute, routeLink, time, title } from './status.js'
  let { value, cluster, fields } = $props()
  const internal = new Set(['id', 'uid', 'resource_version', 'fingerprint', 'cursor', 'annotations',
    'metadata', 'series', 'points', 'text', 'raw', 'manifest', 'log', 'logs'])
  const names = { cpu: 'CPU', cpu_cores: 'CPU cores', gpu: 'GPU', pvc: 'PVC', uid: 'UID', api_version: 'API version',
    memory_capacity_bytes: 'Memory capacity', node_name: 'Node', top_pods: 'Top Pods', tls_probe: 'TLS probe' }
  const caption = key => names[key] ?? title(key)

  function scalar(key, field) {
    if (field == null) return '—'
    if (typeof field === 'boolean') return field ? 'Yes' : 'No'
    if (key === 'timestamp' || key.endsWith('_at') || key.endsWith('_time')) return time(field)
    if (typeof field !== 'number') return String(field)
    const unit = key.endsWith('_bytes') ? 'B' : ({ cpu: '%', memory: '%', temperature: '°C', disk_busy: '%',
      network_errors: 'ops/s' })[key]
    return measure(field, unit)
  }

  function entries(record, keys) {
    if (!record || typeof record !== 'object') return []
    return (keys ?? Object.keys(record)).filter(key => !internal.has(key) &&
      record[key] !== undefined && (record[key] !== null || keys || ['cpu','memory','temperature'].includes(key))).slice(0, 40)
  }
</script>

{#snippet entry(field, key, depth)}
  {#if field == null || typeof field !== 'object'}
    {scalar(key, field)}
  {:else if Array.isArray(field)}
    {#if !field.length}None reported
    {:else if depth < 7}
      <ul class="ce-evidence">
        {#each field.slice(0, 50) as item}<li>{@render entry(item, key, depth + 1)}</li>{/each}
      </ul>
      {#if field.length > 50}<small>First 50 of {field.length} entries shown.</small>{/if}
    {/if}
  {:else if Object.hasOwn(field, 'value') && (field.value == null || typeof field.value === 'number')}
    {measure(field.value, field.unit)}{field.observed_at ? ` · ${time(field.observed_at)}` : ''}
  {:else if depth < 7}
    {@const reference = field.reference ?? field.ref ?? field}
    {@const link = field.verified === false ? null : referenceRoute(reference, cluster)}
    {#if link}<a href={routeLink(link)}>{reference.hostname ?? reference.name ?? caption(key)}</a>{/if}
    {@render facts(field, depth + 1, undefined)}
  {:else}
    {field.name ?? field.status ?? field.kind ?? 'Further evidence omitted'}
  {/if}
{/snippet}

{#snippet facts(record, depth, keys)}
  {@const keysToShow = entries(record, keys)}
  {#if keysToShow.length}
    <dl class="ce-facts">
      {#each keysToShow as key}
        <dt>{caption(key)}</dt><dd>{@render entry(record[key], key, depth)}</dd>
      {/each}
    </dl>
  {/if}
{/snippet}

{@render facts(value, 0, fields)}
