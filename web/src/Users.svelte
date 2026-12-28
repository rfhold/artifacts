<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { Button, TextField } from './lib/ui'

  type Account = {
    id: string
    name: string
    admin: boolean
    suspended: boolean
    revision: number
    sessions: number
    grants: number
  }
  type Action = 'promote' | 'demote' | 'suspend' | 'reactivate' | 'revoke'
  const labels = {
    promote: 'Make platform admin',
    demote: 'Make member',
    revoke: 'Revoke all access',
    suspend: 'Suspend account',
    reactivate: 'Reactivate account',
  }
  const endpoint = '/api/admin/users'
  let me = $state('')
  let users = $state<Account[]>([])
  let filter = $state('')
  let selected = $state('')
  let action = $state<Action>()
  let error = $state('')
  let notice = $state('')
  let busy = $state(true)
  let panel: HTMLElement
  let person = $derived(users.find(user => user.id === selected))
  let matches = $derived(users.filter(user =>
    `${user.name} ${user.id}`.toLowerCase().includes(filter.trim().toLowerCase())))
  let last = $derived(person?.admin && !person.suspended &&
    !users.some(user => user.id !== selected && user.admin && !user.suspended))

  async function reload() {
    busy = true
    error = ''
    action = undefined
    try {
      const result = await fetch(endpoint, { cache: 'no-store' })
      if (!result.ok) {
        if (result.status === 403) {
          users = []
          error = 'Sign in as a platform admin to manage accounts.'
          return
        }
        throw new Error()
      }
      const directory = await result.json()
      users = directory.users
      me = directory.me
    } catch {
      users = []
      error = 'Could not load accounts. Check your connection and try again.'
    } finally {
      busy = false
    }
  }

  async function select(id: string) {
    selected = id
    action = undefined
    notice = error = ''
    await tick()
    panel.querySelector<HTMLElement>('h2, input')?.focus()
  }

  async function apply(account: Account, change: Action) {
    busy = true
    error = notice = ''
    try {
      const result = await fetch(`${endpoint}/${encodeURIComponent(account.id)}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ action: change, revision: account.revision }),
      })
      if (!result.ok && result.status !== 403 && result.status !== 409) throw new Error()
      if (result.ok && account.id === me) {
        window.location.assign('/')
        return
      }
      await reload()
      if (!error && result.ok) notice = change === 'revoke' ? 'Access revoked.' : 'Account updated.'
      else if (!error) error = 'Access or account details changed. Review the latest details and try again.'
    } catch {
      action = undefined
      error = 'Could not confirm the change. Reload the accounts before trying again.'
    } finally {
      busy = false
    }
  }

  onMount(() => { void reload() })
</script>

<section bind:this={panel} aria-label="Platform accounts" aria-busy={busy}>
  {#if error}
    <p role="alert">{error}</p>
    <Button label="Reload accounts" variant="secondary" disabled={busy} onclick={reload} />
  {/if}
  {#if notice}<p role="status">{notice}</p>{/if}
  {#if person}
    {@const account = person}
    {@const state = account.suspended ? 'reactivate' : 'suspend'}
    <div><Button label="Back to users" variant="secondary" disabled={busy} onclick={() => select('')} /></div>
    <h2 tabindex="-1"><bdi>{account.name}</bdi>{account.id === me ? ' · You' : ''}</h2>
    <code>{account.id}</code>
    <div class="card">
      <div class="row">
        <span>Platform role<small>{account.admin ? 'Platform admin' : 'Member'}</small></span>
        {#if !account.suspended || account.admin}
          {@const role = account.admin ? 'demote' : 'promote'}
          <Button label={labels[role]} disabled={busy || last} variant="secondary" onclick={() => action = role} />
        {/if}
      </div>
      <div class="row">
        <span>Access<small>{account.sessions} browser {account.sessions === 1 ? 'session' : 'sessions'} · {account.grants} MCP {account.grants === 1 ? 'grant' : 'grants'}</small></span>
        <Button label="Revoke all" disabled={busy} variant="danger" onclick={() => action = 'revoke'} />
      </div>
      <div class="row">
        <span>{account.suspended ? 'Suspended' : 'Active'}</span>
        <Button label={labels[state]} disabled={busy || last} variant={account.suspended ? 'secondary' : 'danger'} onclick={() => action = state} />
      </div>
    </div>
    {#if last}<p>Make another active account a platform admin before changing your role or suspending your account.</p>{/if}
    {#if action}
      {@const change = action}
      <div class="card confirm" aria-live="polite">
        <strong>{labels[change]}?</strong>
        {#if change === 'suspend' || change === 'revoke'}
          <p>This ends all browser sessions, launches and MCP grants, disconnects servers, and removes app approvals and device notifications. It cancels unfinished builds and their pending promotions. Ownership, private data and public apps stay intact.</p>
          <p>{change === 'suspend' ? 'Sign-in stays blocked until reactivation.' : 'The account can sign in again.'}</p>
        {:else if change === 'reactivate'}
          <p>This restores sign-in as a {account.admin ? 'platform admin' : 'member'}. Old sessions and grants stay revoked.</p>
        {:else}
          <p>{change === 'promote' ? 'Platform admins can manage all accounts.' : 'Members cannot manage accounts.'} Artifact and store permissions stay the same.</p>
        {/if}
        <div class="row">
          <Button label="Cancel" variant="secondary" disabled={busy} onclick={() => action = undefined} />
          <Button label="Confirm" disabled={busy} onclick={() => apply(account, change)} />
        </div>
      </div>
    {/if}
  {:else if users.length}
    <TextField label="Find a name or account ID" bind:value={filter} />
    <h2>Accounts · Authentik</h2>
    <div class="card">
      {#each matches as user (user.id)}
        <div class="row">
          <span><bdi>{user.name}</bdi>{user.id === me ? ' · You' : ''}<small>{user.id} · {user.admin ? 'Platform admin' : 'Member'}</small></span>
          <strong class:suspended={user.suspended}>{user.suspended ? 'Suspended' : 'Active'}</strong>
          <Button label="Manage" variant="secondary" aria-label={`Manage ${user.name}, ${user.id}`} onclick={() => select(user.id)} />
        </div>
      {:else}
        <div class="row">No accounts match your search.</div>
      {/each}
    </div>
    <p>Platform roles control account administration. Each artifact and store has its own access rules.</p>
  {:else if busy}
    <p role="status">Loading accounts…</p>
  {/if}
</section>

<style>
  section { display: grid; gap: 16px; max-width: 52rem; overflow-wrap: anywhere }
  section > * { min-width: 0 }
  h2, p { margin: 0 }
  h2 { font-size: 1.1rem }
  .card { background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius) }
  .row { display: flex; align-items: center; flex-wrap: wrap; gap: 12px; padding: 16px }
  .row + .row { border-top: 1px solid var(--border) }
  span { flex: 1 1 14rem; min-width: 0 }
  small, p, code { display: block; color: var(--muted); line-height: 1.5 }
  strong { font-size: .875rem }
  .suspended, [role="alert"] { color: var(--danger) }
  .confirm { display: grid; padding: 16px; gap: 10px }
  .confirm .row { padding: 0; justify-content: flex-end }
</style>
