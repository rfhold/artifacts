<script lang="ts">
  import { onMount } from 'svelte'
  import { AuthorizationStatus } from '../gen/artifacts/v1/connection_pb'
  import { connections } from './persistence'
  import { Button } from './ui'

  let { id, oauth }: { id: string; oauth: boolean } = $props()
  let authorized = $state(false)
  let scopes = $state<string[]>([])
  let busy = $state(true)
  let pending = $state('')
  let result = $state('')
  let error = $state('')
  let stopped = false
  let timer: ReturnType<typeof setTimeout>

  function failure(e: unknown) {
    error = e instanceof Error ? e.message : 'Could not connect.'
  }

  async function status() {
    const { connection } = await connections.getConnection({ id })
    authorized = !!connection?.authorized
    scopes = connection?.grantedScopes ?? []
  }

  onMount(() => {
    void status().catch(failure).finally(() => busy = false)
    return () => { stopped = true; clearTimeout(timer) }
  })

  async function poll(flowId: string) {
    if (stopped || flowId !== pending) return
    try {
      const flow = await connections.getOAuthFlow({ flowId })
      if (stopped || flowId !== pending) return
      if (flow.status === AuthorizationStatus.PENDING) {
        timer = setTimeout(() => poll(flowId), 1000)
        return
      }
      pending = ''
      if (flow.status === AuthorizationStatus.AUTHORIZED) await status()
      else error = flow.errorMessage || 'Authorization expired. Try again.'
    } catch (e) {
      if (pending === flowId) {
        pending = ''
        failure(e)
      }
    }
  }

  async function act(action: 'authorize' | 'test' | 'disconnect') {
    if (busy) return
    busy = true
    error = result = pending = ''
    clearTimeout(timer)
    const request = { connectionId: id }
    const tab = action === 'authorize' ? window.open('about:blank', '_blank') : null
    try {
      if (action === 'authorize') {
        if (!tab) throw Error('Allow pop-ups to authorize this server.')
        tab.opener = null
        tab.document.body.textContent = 'Discovering OAuth server…'
        const flow = await connections.startOAuth(request)
        if (stopped) { tab.close(); return }
        tab.location.replace(flow.authorizationUrl)
        pending = flow.flowId
        void poll(flow.flowId)
      } else if (action === 'disconnect') {
        await connections.disconnectOAuth(request)
        await status()
      } else {
        const test = await connections.testConnection(request)
        result = `Connected to ${test.serverName}`
        await status()
      }
    } catch (e) {
      tab?.close()
      failure(e)
      if (action === 'test') await status().catch(failure)
    } finally {
      busy = false
    }
  }
</script>

<section>
  {#if oauth}
    <p aria-live="polite">{pending ? 'Waiting for authorization…' : authorized ? 'Authorized' : 'Not authorized'}</p>
    {#if scopes.length}<small>Granted scopes: {scopes.join(' ')}</small>{/if}
  {/if}
  <div>
    {#if oauth}
      <Button label={pending ? 'Restart authorization' : authorized ? 'Reauthorize' : 'Authorize'} disabled={busy} onclick={() => act('authorize')} />
      <Button label={pending || authorized ? 'Disconnect' : 'Reset registration'} variant="secondary" disabled={busy} onclick={() => act('disconnect')} />
    {/if}
    <Button label="Test connection" variant="secondary" disabled={busy || !!pending || (oauth && !authorized)} onclick={() => act('test')} />
  </div>
  {#if result}<p role="status">{result}</p>{/if}
  {#if error}<p role="alert">{error}</p>{/if}
</section>

<style>
  section { display: grid; gap: 10px; border-top: 1px solid var(--border); padding-top: 16px }
  div { display: flex; flex-wrap: wrap; gap: 8px }
  p { margin: 0; overflow-wrap: anywhere }
  [role="alert"] { color: var(--danger) }
</style>
