<script lang="ts">
  import { get } from './access'
  import { Button, TextField } from './ui'

  type Role = 'viewer' | 'editor' | 'admin' | 'importer'
  type ACL = {
    members?: Record<string, Role>
    authenticated?: Role
    public?: boolean
    roles?: object
    assignments?: object
  }
  type Access = { principal: string; revision: number; acl: ACL }
  let { kind, id, disabled = false, saved }: {
    kind: 'artifact' | 'connection' | 'store'
    id: string
    disabled?: boolean
    saved?: () => void
  } = $props()
  let path = $derived(`/access/${kind}/${encodeURIComponent(id)}`)
  let dialog: HTMLDialogElement
  let current = $state.raw<Access>()
  let members = $state<{ user: string; role: Role }[]>([])
  let authenticated = $state<Role | ''>('')
  let publicLaunch = $state(false)
  let policy = $state('')
  let busy = $state(false)
  let error = $state('')

  async function open() {
    busy = true
    error = ''
    current = undefined
    dialog.showModal()
    try {
      current = await get<Access>(path)
      const { acl } = current
      members = Object.entries(acl.members ?? {}).map(([user, role]) => ({ user, role }))
      authenticated = acl.authenticated ?? ''
      publicLaunch = acl.public ?? false
      policy = JSON.stringify({ assignments: acl.assignments ?? {}, roles: acl.roles ?? {} }, null, 2)
    } catch {
      error = 'Could not load access. Only administrators can manage access.'
    } finally {
      busy = false
    }
  }

  async function save(event: SubmitEvent) {
    event.preventDefault()
    if (!current || busy) return
    const acl: ACL = {
      ...current.acl, authenticated: authenticated || undefined,
      members: Object.fromEntries(members.map(m => [m.user.trim(), m.role])),
    }
    if (Object.keys(acl.members!).length !== members.length) {
      error = 'Assign each user ID only once.'
      return
    }
    if (kind === 'artifact') acl.public = publicLaunch
    if (kind === 'store') {
      try {
        const parsed = JSON.parse(policy)
        if (Object.keys(parsed).length !== 2 || [parsed.assignments, parsed.roles].some(
          value => !value || typeof value !== 'object' || Array.isArray(value))) throw Error()
        acl.roles = parsed.roles
        acl.assignments = parsed.assignments
      } catch {
        error = 'Store policy must contain two JSON objects: assignments and roles.'
        return
      }
    }
    busy = true
    error = ''
    try {
      const response = await fetch(path, {
        method: 'PUT', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ acl, revision: current.revision }),
      })
      if (!response.ok) {
        error = response.status === 409 ? 'Access changed. Close this window and reopen it to review the latest policy.'
          : `Could not save access (${response.status}). Check your permissions and policy.`
        return
      }
      dialog.close()
      saved?.()
    } catch {
      error = 'Could not reach the server. Reopen access to check the current policy.'
    } finally {
      busy = false
    }
  }
</script>

{#snippet roles()}
  {#if kind === 'artifact'}<option value="importer">Importer</option>{/if}
  <option value="viewer">Viewer</option>
  <option value="editor">Editor</option>
  <option value="admin">Administrator</option>
{/snippet}

<Button label="Manage access" variant="secondary" disabled={disabled || busy} onclick={open} />
<dialog bind:this={dialog} aria-label="Manage access" oncancel={event => { if (busy) event.preventDefault() }}>
  <form onsubmit={save}>
    <h2>Manage {kind} access</h2>
    {#if current}
      <p>Owner: <code>{current.principal}</code></p>
      {#if kind === 'artifact'}
        <p>Importers can bundle exports without launch access. Viewers can launch the promoted version. Editors can also view source, edit and preview. Administrators can promote versions and manage access.</p>
        <label><input type="checkbox" bind:checked={publicLaunch} /> Allow public launch</label>
        <p>Anonymous visitors need public store access in both the version and the store policy.</p>
      {:else if kind === 'connection'}
        <p>Each user connects their own account. Access does not share your credentials.</p>
      {:else}
        <p>Store roles control data access separately. Administrators can change the policy. Only creators can access their private data.</p>
      {/if}
      <label>Everyone who signs in
        <select bind:value={authenticated}><option value="">No group access</option>{@render roles()}</select>
      </label>
      {#each members as member, index (member)}
        <div>
          <TextField label="User ID" required pattern=".*\S.*" bind:value={member.user} />
          <label>Role<select bind:value={member.role}>{@render roles()}</select></label>
          <Button label="Remove" variant="secondary" onclick={() => members.splice(index, 1)} />
        </div>
      {/each}
      <div><Button label="Add user" variant="secondary" onclick={() => members.push({ user: '', role: 'viewer' })} /></div>
      {#if kind === 'store'}
        <label>Store policy (JSON)
          <textarea rows="12" required spellcheck="false" bind:value={policy}></textarea>
        </label>
        <details>
          <summary>Store policy example</summary>
          <p>Assign roles by user ID, <code>authenticated</code> or <code>public</code>. Grants specify operations, a collection or object prefix, and a scope: own, shared or all.</p>
          <pre>{JSON.stringify({
            assignments: { 'user-id': ['contributor'] },
            roles: {
              collections: { notes: { authorField: 'authorId', visibilityField: 'visibility' } },
              grants: { contributor: [{ collection: 'notes', operations: ['create', 'read'], scope: 'own' }] },
            },
          }, null, 2)}</pre>
          <p>Set collection rules before first use. The server stamps the author ID. Only the creator can switch visibility between private and shared.</p>
        </details>
      {/if}
    {:else if busy}
      <p>Loading access…</p>
    {/if}
    {#if error}<p role="alert">{error}</p>{/if}
    <footer>
      <Button label="Close" variant="secondary" disabled={busy} onclick={() => dialog.close()} />
      {#if current}<Button type="submit" label="Save access" disabled={busy} />{/if}
    </footer>
  </form>
</dialog>

<style>
  dialog { width: min(94vw, 660px); padding: 0; background: var(--surface); color: var(--ink); border: 1px solid var(--line); border-radius: var(--panel-radius) }
  dialog::backdrop { background: #0009 }
  form { gap: 14px; overflow-wrap: anywhere }
  div { display: flex; flex-wrap: wrap; gap: 10px; align-items: end }
  div :global(label:first-child) { flex: 1 1 200px; min-width: 0 }
  select, textarea { display: block; width: 100%; margin-top: 6px; padding: 9px; background: var(--plate); color: var(--ink); border: 1px solid var(--line); border-radius: var(--radius) }
  textarea { font: .88em/1.6 var(--mono) }
  pre { white-space: pre-wrap }
  summary { cursor: pointer; color: var(--accent) }
  [role=alert] { color: var(--danger) }
</style>
