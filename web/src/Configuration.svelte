<script lang="ts">
  import { ChevronRight, Plus, Plug, User } from '@lucide/svelte'
  import Users from './Users.svelte'
  import Sharing from './lib/Sharing.svelte'
  import { get, warnings } from './lib/access'
  import { Button, EmptyState, TextField } from './lib/ui'
  import ArtifactEditor from './lib/ArtifactEditor.svelte'
  import Launch from './lib/Launch.svelte'
  import Origins from './lib/Origins.svelte'
  import { loadArtifacts, type Artifact } from './lib/artifacts'
  import { DocumentKind, list, write, listShells, listConnections } from './lib/persistence'
  import { AuthMode } from './gen/artifacts/v1/connection_pb'
  import ConnectionActions from './lib/ConnectionActions.svelte'
  import type { Shell } from './gen/artifacts/v1/artifact_pb'
  import ServerForm from './lib/ServerForm.svelte'
  import StoreExplorer from './lib/stores/StoreExplorer.svelte'

  let { profile, refresh }: { profile: { id: string; name: string }; refresh: () => Promise<void> } = $props()
  let nameStatus = $state('')
  async function rename(event: SubmitEvent & { currentTarget: HTMLFormElement }) {
    event.preventDefault()
    const name = new FormData(event.currentTarget).get('name')
    nameStatus = ''
    try {
      const response = await fetch('/auth/me', {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ name }),
      })
      if (!response.ok) throw Error()
      await refresh()
      nameStatus = 'Display name saved.'
    } catch {
      nameStatus = 'Could not save your display name.'
    }
  }
  let logoutError = $state(false)
  async function logout() {
    if (dirty && !confirm('Discard unsaved changes?')) return
    try {
      const response = await fetch('/auth/logout', { method: 'POST' })
      if (!response.ok) throw Error()
      dirty = false
    } catch {
      logoutError = true
      return
    }
    try {
      localStorage.setItem('artifacts-logout', crypto.randomUUID())
    } finally {
      location.replace('/')
    }
  }
  type Shared = { id: string; title: string; origin: string }
  let artifacts = $state.raw<Artifact[]>()
  let shells = $state.raw<Shell[]>([])
  let shellError = $state(false)
  listShells().then(result => shells = result).catch(() => shellError = true)
  let loadError = $state(false)
  loadArtifacts().then(rows => artifacts = rows).catch(() => loadError = true)
  type Server = { id: string; revision: number; displayName: string; endpoint: string; auth: 'none' | 'dcr'; requestedScopes: string[]; forceDcr?: boolean }
  let servers = $state.raw<Server[]>([])
  let serverError = $state('')
  let saving = $state(false)
  list<Server>(DocumentKind.CONNECTION).then(rows => servers = rows).catch(() => serverError = 'Could not load servers.')
  let path = $state(location.pathname)
  let shared = $derived(path === '/' ? get<{ artifacts: Shared[] }>('/access') : undefined)
  let available = $derived(path === '/connections' ? listConnections() : undefined)
  let search = $state(location.search)
  let fragment = location.hash
  function syncLocation() {
    path = location.pathname
    search = location.search
    fragment = location.hash
  }
  let launchId = $derived(path.match(/^\/launch\/([^/]+)(?:\/|$)/)?.[1])
  let admin = $state<'checking' | 'allowed' | 'denied' | 'error'>('checking')
  let retry = $state(0)
  $effect(() => {
    if (launchId) return
    profile
    retry
    const controller = new AbortController()
    fetch('/api/admin/users', { cache: 'no-store', signal: controller.signal })
      .then(async response => {
        if (response.status === 403) return 'denied'
        if (!response.ok || !Array.isArray((await response.json()).users)) return 'error'
        return 'allowed'
      })
      .then(result => { if (!controller.signal.aborted) admin = result })
      .catch(() => { if (!controller.signal.aborted) admin = 'error' })
    return () => controller.abort()
  })
  let status = $derived(launchId ? [] : warnings('/notifications/status'))
  let dirty = $state(false)
  let configuring = $derived(path === '/connections' || path.startsWith('/connections/'))
  let exploring = $derived(path === '/stores' || path.startsWith('/stores/'))
  let server = $derived(servers.find(item => path === `/connections/${item.id}`))
  let current = $derived(artifacts?.find(item => path === `/artifacts/${item.id}`))
  let heading = $derived(path === '/profile' ? 'Profile' : path === '/origins' ? 'Origins' : exploring ? 'Data stores' : path === '/connections' ? 'MCP servers' : path === '/connections/new' ? 'Add MCP server' :
    server ? 'Edit MCP server' : path === '/' ? 'Library' : path === '/users' ? 'Users' : path === '/artifacts/new' ? 'New artifact' :
    current ? current.versions.at(-1)!.title : 'Page not found')

  function navigate(url: string) {
    if (dirty && !confirm('Discard unsaved changes?')) return
    dirty = false
    history.pushState(null, '', url)
    syncLocation()
  }

  function follow(event: MouseEvent & { currentTarget: HTMLAnchorElement }) {
    if (event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
    event.preventDefault()
    navigate(event.currentTarget.pathname)
  }

  async function updateServer(fields?: Omit<Server, 'id' | 'revision'>) {
    if (saving) return
    saving = true
    serverError = ''
    try {
      if (fields) await write(DocumentKind.CONNECTION, { id: server?.id ?? crypto.randomUUID(), revision: server?.revision ?? 0, ...fields })
      else if (server) await write(DocumentKind.CONNECTION, server, true)
      servers = await list<Server>(DocumentKind.CONNECTION)
      navigate('/connections')
    } catch (e) {
      serverError = e instanceof Error ? e.message : 'Could not save server.'
    } finally {
      saving = false
    }
  }
</script>

<svelte:window onpopstate={() => {
  const sameLaunch = launchId && location.pathname.match(/^\/launch\/([^/]+)/)?.[1] === launchId && location.search === search
  if (sameLaunch) syncLocation()
  else if (dirty && !confirm('Discard unsaved changes?')) history.pushState(null, '', path + search + fragment)
  else {
    dirty = false
    syncLocation()
  }
}} />
<svelte:head><title>{launchId ? 'Artifact' : heading} · Configuration</title></svelte:head>

{#if launchId}
  <Launch id={launchId} versionId={new URLSearchParams(search).get('version') ?? undefined} {navigate} bind:dirty onRoute={syncLocation} />
{:else}
<header>
  <nav>
    <a href="/" class="brand" onclick={follow}>ARTIFACTS</a>
    <div class="tabs">
      <a href="/" onclick={follow} aria-current={path === '/' || path.startsWith('/artifacts/') ? 'page' : undefined}>Library</a>
      <a href="/origins" onclick={follow} aria-current={path === '/origins' ? 'page' : undefined}>Origins</a>
      <a href="/connections" onclick={follow} aria-current={configuring ? 'page' : undefined}>MCP servers</a>
      <a href="/stores" onclick={follow} aria-current={exploring ? 'page' : undefined}>Stores</a>
      {#if admin === 'allowed'}
        <a href="/users" onclick={follow} aria-current={path === '/users' ? 'page' : undefined}>Users</a>
      {/if}
    </div>
    <a href="/profile" class="profile" onclick={follow} aria-current={path === '/profile' ? 'page' : undefined}><User size={16} aria-hidden="true" />{profile.name || 'Profile'}</a>
  </nav>
</header>

<main class:exploring={exploring || !!current}>
  {#await status then messages}
    {#each messages as message}<p class="notice" role="status">{message}</p>{/each}
  {:catch}
    <p class="notice">Could not check notification rules.</p>
  {/await}
  {#if path === '/users'}
    <div class="heading">
      <h1>Users</h1>
      {#if admin === 'allowed'}<span>Platform admin</span>{/if}
    </div>
    {#if admin === 'allowed'}
      <Users />
    {:else if admin === 'checking'}
      <p role="status">Checking access…</p>
    {:else if admin === 'error'}
      <p role="alert">Could not check administrator access.</p>
      <Button label="Try again" onclick={() => { admin = 'checking'; retry++ }} />
    {:else}
      <p role="alert">Only platform administrators can manage users.</p>
      <a href="/" onclick={follow}>Back to library</a>
    {/if}
  {:else if exploring}
    {#key path}
      <StoreExplorer {path} {navigate} bind:dirty />
    {/key}
  {:else}
  <div class="heading">
    <h1>{heading}</h1>
    {#if path === '/' && artifacts}
      <Button label="New artifact" icon={Plus} onclick={() => navigate('/artifacts/new')} />
    {:else if path === '/connections'}
      <Button label="Add server" icon={Plus} onclick={() => navigate('/connections/new')} />
    {/if}
  </div>
  {#if path === '/' && artifacts}
    <h2 class="shared">Your artifacts · {artifacts.length}</h2>
  {:else if current}
    <a class="back" href="/" onclick={follow}>← Library</a>
  {/if}
  <div class="panel">
    {#if configuring && serverError}<p role="alert" class="row">{serverError}</p>{/if}
    {#if path === '/profile'}
      <form onsubmit={rename}>
        <TextField name="name" label="Display name" required pattern=".*\S.*" maxlength={80} value={profile.name} />
        <div><Button type="submit" label="Save name" /></div>
        {#if nameStatus}<p role="status">{nameStatus}</p>{/if}
      </form>
      <div class="row">
        <h2>User ID</h2>
        <p>Share this user ID with the owner to request access.</p>
        <code>{profile.id}</code>
        {#if logoutError}<p role="alert">Could not sign out. Try again.</p>{/if}
        <Button label="Sign out" variant="secondary" onclick={logout} />
      </div>
    {:else if path === '/origins'}
      <Origins artifacts={artifacts ?? []} {navigate} bind:dirty />
    {:else if path === '/connections'}
      <div class="row" style="display:flex;align-items:center;gap:10px">
        <Plug size={20} />
        <div><strong>Artifacts</strong><p>Local tools, stores and resources</p></div>
        <span>Built-in</span>
      </div>
      {#each servers as item (item.id)}
        <a class="row" href="/connections/{item.id}" onclick={follow}>
          <Plug size={20} />
          <div><strong>{item.displayName}</strong><p>{item.endpoint}</p></div>
          <span>{item.auth === 'dcr' ? 'OAuth' : 'No auth'}</span>
          <ChevronRight size={17} />
        </a>
      {/each}
      {#await available then items}
        {#each items ?? [] as item (item.id)}
          {#if item.target.case === 'remote' && !servers.some(server => server.id === item.id)}
            <div class="row">
              <strong>{item.target.value.displayName} · Shared</strong>
              <p>{item.target.value.endpoint}</p>
              <ConnectionActions id={item.id} oauth={item.target.value.auth === AuthMode.OAUTH_DCR} />
            </div>
          {/if}
        {/each}
      {:catch}
        <p role="alert" class="row">Could not load shared servers.</p>
      {/await}
    {:else if server || path === '/connections/new'}
      {#key path}
        {#if server}<Sharing kind="connection" id={server.id} />{/if}
        <ServerForm {server} save={updateServer} cancel={() => navigate('/connections')} remove={() => updateServer()} />
      {/key}
    {:else if !artifacts}
      <p class="row" role={loadError ? 'alert' : 'status'}>{loadError ? 'Could not load artifacts.' : 'Loading artifacts…'}</p>
    {:else if path === '/'}
      {#each artifacts as artifact (artifact.id)}
        {@const latest = artifact.versions.at(-1)!}
        {@const title = typeof latest?.title === 'string' && latest.title.trim() || 'Untitled artifact'}
        <a class="row" href="/artifacts/{artifact.id}" onclick={follow}>
          <span class="initial" aria-hidden="true">{[...title][0]}</span>
          <div><strong>{title}</strong><p>{shells.find(s => s.id === latest?.shellId)?.displayName ?? latest?.shellId} · {latest?.entry}</p>
            <span>{artifact.promoted ? `v${artifact.promoted} live` : 'Not promoted'}{artifact.promoted !== artifact.versions.length ? ` · v${artifact.versions.length} draft` : ''}</span>
          </div>
          <span class="action">Edit <ChevronRight size={16} /></span>
        </a>
      {:else}
        <EmptyState title="No artifacts yet" description="Create an artifact to configure its shell and entry file." />
      {/each}
    {:else if (current || path === '/artifacts/new') && !shells.length}
      <p class="row" role={shellError ? 'alert' : 'status'}>{shellError ? 'Could not load shells.' : 'Loading shells…'}</p>
    {:else if current || path === '/artifacts/new'}
      {#key path}
        <ArtifactEditor artifact={current} userId={profile.id} {artifacts} {shells} {navigate} bind:dirty updated={rows => artifacts = rows} />
      {/key}
    {:else}
      <a class="row" href="/" onclick={follow}>Back to artifacts</a>
    {/if}
  </div>
  {#if shared}
    {#await shared then result}
      {#if result.artifacts.length}
        <h2 class="shared">Available to launch</h2>
        <div class="panel">
          {#each result.artifacts as item (item.id)}
            <a class="row" href={item.origin} rel="noreferrer">
              <div><strong>{item.title}</strong><p>{item.origin}</p></div>
              <span class="action">Launch <ChevronRight size={16} /></span>
            </a>
          {/each}
        </div>
      {/if}
    {:catch}
      <p class="notice">Could not load shared artifacts.</p>
    {/await}
  {/if}
  {/if}
</main>
{/if}

<style>
  header { border-bottom: 1px solid var(--border) }
  nav, .heading, nav a, a.row, span { display: flex; align-items: center; gap: var(--gap) }
  nav, .heading { justify-content: space-between; flex-wrap: wrap }
  nav { width: min(92%, 1080px); margin: auto; padding: 12px 0 }
  nav a, a.row { text-decoration: none; min-height: var(--target) }
  nav a { color: var(--muted); font-size: 14px }
  nav a:hover, nav a[aria-current], .brand { color: var(--accent) }
  nav a[aria-current] { text-decoration: underline; text-underline-offset: 6px }
  .brand { font: 24px var(--dots) }
  .profile { max-width: 22%; gap: 6px; overflow-wrap: anywhere }
  code { display: block; margin: 12px 0 20px; overflow-wrap: anywhere; user-select: all }
  .shared { margin: 28px 0 10px; font-size: 13px; color: var(--muted) }
  .back { display: inline-block; margin-bottom: 16px }
  .notice { margin-bottom: 16px; padding: 14px; border-radius: var(--radius); background: var(--tint); color: var(--ink) }
  .tabs { display: flex; flex-wrap: wrap; gap: 4px 20px; margin-left: auto }
  span { color: var(--system); font-size: 13px; gap: 6px }
  .initial { flex: none; width: 44px; height: 44px; justify-content: center; font: 26px var(--dots); background: var(--plate); border-radius: var(--radius); overflow: hidden }
  .action { padding: 8px 12px; background: var(--plate); border: 1px solid var(--line); border-radius: var(--radius); color: var(--accent) }
  main { margin: clamp(30px, 5vw, 48px) auto; width: min(92%, 880px) }
  main.exploring { width: min(92%, 1080px); margin-top: 36px }
  .heading { margin-bottom: 22px }
  .panel {
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--panel-radius);
  }
  .row { gap: var(--gap); padding: 20px }
  .row + .row { border-top: 1px solid var(--border) }
  a.row { color: var(--ink) }
  a.row:first-child { border-top-left-radius: inherit; border-top-right-radius: inherit }
  a.row:last-child { border-bottom-left-radius: inherit; border-bottom-right-radius: inherit }
  a.row:hover { background: var(--tint) }
  .row div { flex: 1; min-width: 0; overflow-wrap: anywhere }
  .row div p { font-size: 13px; color: var(--muted) }
  @media (max-width: 890px) {
    nav { gap: 4px; padding: 8px 0 }
    .profile { max-width: 42% }
    .tabs { order: 3; width: 100%; gap: 0 14px }
    .tabs a { font-size: 13px }
    .initial { display: none }
    a.row, .heading { gap: 8px }
    .row { padding: 14px }
  }
</style>
