<script lang="ts">
  import { ChevronRight, FileCode2, Plus, Plug, User } from '@lucide/svelte'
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
  let status = $derived(launchId ? [] : warnings('/notifications/status'))
  let dirty = $state(false)
  let configuring = $derived(path === '/connections' || path.startsWith('/connections/'))
  let exploring = $derived(path === '/stores' || path.startsWith('/stores/'))
  let server = $derived(servers.find(item => path === `/connections/${item.id}`))
  let current = $derived(artifacts?.find(item => path === `/artifacts/${item.id}`))
  let heading = $derived(path === '/profile' ? 'Profile' : path === '/origins' ? 'Origins' : exploring ? 'Data stores' : path === '/connections' ? 'MCP servers' : path === '/connections/new' ? 'Add MCP server' :
    server ? 'Edit MCP server' : path === '/' ? 'Artifacts' : path === '/artifacts/new' ? 'New artifact' :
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
      <a href="/" onclick={follow}><img src="/favicon.svg" alt="" width="30" />Configuration</a>
    <div class="tabs">
      <a href="/" onclick={follow} aria-current={path === '/' || path.startsWith('/artifacts/') ? 'page' : undefined}>Artifacts</a>
      <a href="/origins" onclick={follow} aria-current={path === '/origins' ? 'page' : undefined}>Origins</a>
      <a href="/connections" onclick={follow} aria-current={configuring ? 'page' : undefined}>MCP servers</a>
      <a href="/stores" onclick={follow} aria-current={exploring ? 'page' : undefined}>Stores</a>
    </div>
    <a href="/profile" class="profile" onclick={follow}><User size={16} />{profile.name || 'Profile'}</a>
  </nav>
</header>

<main class:exploring={exploring || !!current}>
  {#await status then messages}
    {#each messages as message}<p class="notice" role="status">{message}</p>{/each}
  {:catch}
    <p class="notice">Could not check notification rules.</p>
  {/await}
  {#if exploring}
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
      <p class="row">{loadError ? 'Could not load artifacts.' : 'Loading artifacts…'}</p>
    {:else if path === '/'}
      {#each artifacts as artifact (artifact.id)}
        {@const latest = artifact.versions.at(-1)!}
        <a class="row" href="/artifacts/{artifact.id}" onclick={follow}>
          <FileCode2 size={20} />
          <div><strong>{latest.title}</strong><p>{shells.find(s => s.id === latest.shellId)?.displayName ?? latest.shellId} · {latest.entry} · v{artifact.versions.length}</p></div>
          <span>{artifact.promoted ? `Promoted v${artifact.promoted}` : 'Not promoted'}</span>
          <ChevronRight size={17} />
        </a>
      {:else}
        <EmptyState title="No artifacts yet" description="Create an artifact to configure its shell and entry file." />
      {/each}
    {:else if (current || path === '/artifacts/new') && !shells.length}
      <p class="row">{shellError ? 'Could not load shells.' : 'Loading shells…'}</p>
    {:else if current || path === '/artifacts/new'}
      {#key path}
        <ArtifactEditor artifact={current} {artifacts} {shells} {navigate} bind:dirty updated={rows => artifacts = rows} />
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
              Open <ChevronRight size={17} />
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
  header { background: var(--surface); border-bottom: 1px solid var(--border) }
  nav, .heading, a, span { display: flex; align-items: center; gap: 10px }
  nav, .heading { justify-content: space-between }
  nav { max-width: 1160px; margin: auto; padding: 18px 5% }
  nav a { font-size: 18px; font-weight: 680; letter-spacing: -.04em }
  .profile { font-size: 14px; overflow-wrap: anywhere }
  code { display: block; margin: 12px 0 20px; overflow-wrap: anywhere; user-select: all }
  .shared { margin: 28px 0 12px }
  .notice { margin-bottom: 16px; padding: 14px; border-radius: var(--radius); background: var(--tint); color: var(--ink) }
  .tabs { display: flex; gap: 4px; margin: 0 auto 0 24px }
  .tabs a { padding: 7px 12px; font-size: 14px; font-weight: 500; letter-spacing: normal; color: var(--muted) }
  .tabs a:hover { color: var(--ink) }
  .tabs a[aria-current] { background: var(--tint); color: var(--accent); border-radius: var(--radius) }
  @media (max-width: 680px) {
    nav { flex-wrap: wrap }
    .tabs { order: 3; width: 100%; margin: 6px 0 0; flex-wrap: wrap }
    h1 { font-size: 21px }
    .row { gap: 8px; padding: 14px }
  }
  span { color: var(--muted); font-size: 13px; gap: 6px }
  main { margin: clamp(32px, 7vw, 76px) auto; width: min(90%, 800px) }
  main.exploring { width: min(92%, 1080px); margin-top: 36px }
  .heading { margin-bottom: 22px }
  .panel {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: calc(var(--radius) + 4px);
    box-shadow: 0 2px 4px #191b2405;
  }
  .row { gap: var(--gap); padding: 20px }
  .row + .row { border-top: 1px solid var(--border) }
  .row:hover { color: var(--accent) }
  .row div { flex: 1; min-width: 0; overflow-wrap: anywhere }
  .row p { font-size: 13px }
</style>
