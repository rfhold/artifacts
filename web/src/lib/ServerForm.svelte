<script lang="ts">
  import { untrack } from 'svelte'
  import { Button, TextField } from './ui'
  import ConnectionActions from './ConnectionActions.svelte'

  type Fields = {
    displayName: string
    endpoint: string
    auth: 'none' | 'dcr'
    requestedScopes: string[]
    forceDcr?: boolean
  }

  let { server, save, cancel, remove }: {
    server?: Fields & { id: string }
    save: (fields: Fields) => void
    cancel: () => void
    remove: () => void
  } = $props()

  let auth = $state(untrack(() => server?.auth ?? 'dcr'))
  let endpoint = $state(untrack(() => server?.endpoint ?? ''))
  let error = $state('')
  let changed = $state(false)

  function submit(event: SubmitEvent & { currentTarget: HTMLFormElement }) {
    event.preventDefault()
    const url = URL.parse(endpoint)
    if (!url || !['https:', 'http:'].includes(url.protocol) || url.username || url.password || url.hash) {
      error = 'Enter an HTTP or HTTPS URL without credentials or a fragment.'
      return
    }
    const data = new FormData(event.currentTarget)
    const scopes = String(data.get('scopes') ?? '').split(/\s+/).filter(Boolean)
    save({
      displayName: String(data.get('displayName')).trim(),
      endpoint: url.href,
      auth,
      requestedScopes: [...new Set(scopes)],
      forceDcr: data.has('forceDcr'),
    })
  }
</script>

<form onsubmit={submit} oninput={() => changed = true}>
  <TextField name="displayName" label="Name" value={server?.displayName} placeholder="Project tools" required pattern=".*\S.*" />
  <div>
    <TextField label="Server URL" bind:value={endpoint} placeholder="https://example.com/mcp"
      required {error} oninput={() => error = ''} />
  </div>
  <label>
    Authentication
    <select bind:value={auth}>
      <option value="dcr">OAuth (client metadata or dynamic registration)</option>
      <option value="none">None</option>
    </select>
  </label>
  {#if auth === 'dcr'}
    <label class="checkbox">
      <input type="checkbox" name="forceDcr" checked={server?.forceDcr ?? false} />
      Force DCR (skip client metadata)
    </label>
    <div>
      <TextField name="scopes" label="Requested scopes" placeholder="read write"
        hint="Leave blank to discover scopes automatically, or enter a space-separated list to override." value={server?.requestedScopes.join(' ')} />
    </div>
  {/if}
  {#if server && !changed}
    <ConnectionActions id={server.id} oauth={auth === 'dcr'} />
  {:else}
    <p>Save the server before connecting.</p>
  {/if}
  <footer>
    {#if server}
      <Button variant="danger" label="Remove" onclick={() => { if (confirm('Remove this server?')) remove() }} />
    {/if}
    <div>
      <Button variant="secondary" label="Cancel" onclick={cancel} />
      <Button type="submit" label="Save server" />
    </div>
  </footer>
</form>

<style>
  label { display: grid; gap: 6px; font-weight: 550 }
  .checkbox { display: flex; align-items: center }
  select {
    min-width: 0;
    width: 100%;
    padding: 10px;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    font-weight: 400;
  }
</style>
