<script>
  import { notifications, standalone } from 'shell:bridge'
  import { time, title } from './status.js'
  let { clusters, visible, manualRevision } = $props()
  const id = 'cluster-explorer-critical'
  const severities = ['critical', 'warning', 'info']
  const defaultSeverity = 'critical'
  const fleetScope = '*'
  const installed = standalone()
  let permission = $state('')
  let rule = $state(null)
  let scope = $state(fleetScope)
  let severity = $state(defaultSeverity)
  let busy = $state(false)
  let message = $state('')
  let loadFailed = $state(false)

  async function readDevice() {
    permission = await notifications.permission()
    if (permission === 'unsupported') return
    const rules = await notifications.listSubscriptions()
    rule = rules.find(item => item.id === id) ?? null
    scope = rule?.event?.arguments?.cluster ?? fleetScope
    const savedSeverity = rule?.event?.arguments?.severity
    severity = severities.includes(savedSeverity) ? savedSeverity : defaultSeverity
    loadFailed = false
  }

  $effect(() => {
    manualRevision
    if (!visible || !installed) return
    readDevice().catch(() => {
      loadFailed = true
      message = 'Device preferences are unavailable. Open Artifacts device settings to review access.'
    })
  })

  async function configure(enabled) {
    busy = true
    message = ''
    try {
      if (!enabled) {
        await notifications.unsubscribe(id)
        rule = null
        message = 'Alerts are off for this device.'
        return
      }
      if (permission !== 'granted') permission = await notifications.requestPermission()
      if (permission !== 'granted') {
        message = 'This device did not grant notification permission.'
        return
      }
      await notifications.subscribe({
        id, server: 'homelab',
        event: { name: 'alert.transition', arguments: { severity, ...(scope !== fleetScope ? { cluster: scope } : {}) } },
        notification: {
          title: 'Cluster Explorer alert',
          body: 'Open Cluster Explorer to review the incident.',
          url: '/alerts/{{data.episode}}',
          tag: 'cluster-explorer-{{id}}',
        },
      })
      await readDevice()
      message = rule ? `${title(severity)} alerts are on for this device.` : 'Device review is required before alerts can start.'
    } catch {
      message = 'The device could not save this preference. Check browser permission and Artifacts device settings.'
    } finally {
      busy = false
    }
  }
</script>

<section class="ce-card" aria-labelledby="device-alerts">
  <h2 id="device-alerts">Device notifications</h2>
  {#if !installed || permission === 'unsupported'}
    <p>Install Cluster Explorer through Artifacts on a supported device to opt in.</p>
  {:else}
    <p>Only new, unsuppressed incidents of the selected severity. Lock-screen notifications do not name the target.</p>
    <p class="ce-fresh">Artifacts device settings show grant expiry and paused rules.</p>
    {#if rule?.paused}<p role="status">Paused: {rule.paused}</p>{/if}
    {#if rule?.expires_at ?? rule?.expiresAt}<p>Grant expires {time(rule.expires_at ?? rule.expiresAt)}.</p>{/if}
    {#if permission === 'denied'}<p role="status">The browser denies notifications for this installation.</p>{/if}
    <div class="ce-controls">
      <label>Alert scope
        <select bind:value={scope} disabled={busy || loadFailed}>
          <option value={fleetScope}>All clusters and unassigned hosts</option>
          <option value="">Unassigned hosts only</option>
          {#each [...new Set([...clusters.map(cluster => cluster.name), scope].filter(name => name && name !== fleetScope))] as cluster}
            <option value={cluster}>{cluster}</option>
          {/each}
        </select>
      </label>
      <label>Alert severity
        <select bind:value={severity} disabled={busy || loadFailed}>
          {#each severities as choice}<option value={choice}>{title(choice)}</option>{/each}
        </select>
      </label>
      <button type="button" disabled={busy || loadFailed || permission === 'denied' || !permission}
        onclick={() => configure(true)}>{rule ? 'Save alert preferences' : `Enable ${severity} alerts`}</button>
      {#if rule}<button type="button" disabled={busy} onclick={() => configure(false)}>Turn off on this device</button>{/if}
    </div>
  {/if}
  {#if message}<p role="status">{message}</p>{/if}
</section>
