<script lang="ts">
  import { Button, TextField } from './ui'
  import { builds, listOrigins } from './persistence'
  import type { Origin } from '../gen/artifacts/v1/build_pb'
  import type { Artifact } from './artifacts'

  let { artifacts, navigate, dirty = $bindable() }: {
    artifacts: Artifact[]
    navigate: (path: string) => void
    dirty: boolean
  } = $props()

  let origins = $state.raw<Origin[]>()
  let editing = $state.raw<Origin>()
  let address = $state('')
  let error = $state('')
  let busy = $state(false)
  listOrigins().then(rows => origins = rows).catch(() => error = 'Could not load origins.')

  function edit(row?: Origin) {
    if (dirty && !confirm('Discard unsaved changes?')) return
    dirty = false
    editing = row
    address = row?.origin ?? ''
    error = ''
  }

  async function save(remove?: Origin) {
    if (busy || (remove && !confirm(`Delete ${remove.origin}?`))) return
    error = ''
    busy = true
    try {
      if (remove) await builds.deleteOrigin({ id: remove.id })
      else await builds.saveOrigin({ id: editing?.id, origin: address.trim() })
      dirty = false
      edit()
      origins = await listOrigins()
    } catch (e) {
      error = e instanceof Error ? e.message : 'Could not update origins.'
    } finally {
      busy = false
    }
  }
</script>

<svelte:window onbeforeunload={event => { if (dirty) event.preventDefault() }} />
<form onsubmit={event => { event.preventDefault(); void save() }} oninput={() => dirty = true}>
  <p>Assign each origin to one artifact in its settings. Point the host to the runtime server.</p>
  <div>
    <TextField label="Origin" bind:value={address} required placeholder="http://blog.localhost:8081"
      hint="Enter an HTTP or HTTPS origin without a path, e.g. http://localhost:8081." disabled={busy} />
  </div>
  {#if error}<p role="alert">{error}</p>{/if}
  <div class="actions">
    {#if editing}<Button label="Cancel" variant="secondary" disabled={busy} onclick={() => edit()} />{/if}
    <Button label={editing ? 'Save origin' : 'Add origin'} type="submit" disabled={busy || !address.trim()} />
  </div>
</form>
{#each origins ?? [] as row (row.id)}
  <div class="row">
    <div>
      <strong>{row.origin}</strong>
      {#if row.artifactId}
        <button onclick={() => navigate(`/artifacts/${row.artifactId}`)}>
          {artifacts.find(a => a.id === row.artifactId)?.versions.at(-1)?.title ?? 'Assigned artifact'}
        </button>
      {:else}
        <p>Unassigned</p>
      {/if}
    </div>
    <Button label="Edit" variant="secondary" disabled={busy || editing?.id === row.id} onclick={() => edit(row)} />
    <Button label="Delete" variant="danger" disabled={busy || !!row.artifactId || dirty} onclick={() => save(row)} />
  </div>
{:else}
  {#if !error}<p class="row">{origins ? 'No origins yet.' : 'Loading origins…'}</p>{/if}
{/each}

<style>
  .actions, .row { display: flex; align-items: center; gap: 10px; justify-content: flex-end; flex-wrap: wrap }
  .row { border-top: 1px solid var(--border); padding: 18px; justify-content: flex-start }
  .row div { margin-right: auto; overflow-wrap: anywhere }
  button { display: block; background: none; border: none; color: var(--accent); cursor: pointer; padding: 0 }
  [role=alert] { color: var(--danger) }
</style>
