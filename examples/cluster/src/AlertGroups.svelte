<script>
  import {
    age, alertCluster, alertId, alertName, alertStart, alertTarget, groupedAlerts, href,
    routeLink, severity, title,
  } from './status.js'
  let { alerts, now } = $props()
  let groups = $derived(groupedAlerts(alerts))
</script>

{#snippet row(alert)}
  {@const id = alertId(alert)}
  <div class="ce-alert">
    <span class="ce-severity" data-severity={severity(alert)}>{title(severity(alert))}</span>
    <div>
      {#if id}<a class="ce-row-title" href={routeLink(href('alerts', id))}>{alertName(alert)}</a>
      {:else}<strong>{alertName(alert)}</strong>{/if}
      <small>{alertCluster(alert) || 'No cluster match'} · {alertTarget(alert)}
        {alert.silenced ? ' · Silenced' : ''}{alert.inhibited ? ' · Inhibited' : ''}</small>
    </div>
    <span>{age(alertStart(alert), now)}</span>
  </div>
{/snippet}

<ul class="ce-alerts">
  {#each groups as group}
    <li>
      {#if group.length > 1}
        <details>
          <summary><span class="ce-severity" data-severity={severity(group[0])}>{title(severity(group[0]))}</span>
            <strong>{alertName(group[0])}</strong> · {alertTarget(group[0])} · {group.length} instances</summary>
          {#each group as alert}{@render row(alert)}{/each}
        </details>
      {:else}
        {@render row(group[0])}
      {/if}
    </li>
  {/each}
</ul>
