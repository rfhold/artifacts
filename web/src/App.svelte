<script lang="ts">
  import { ChevronRight, FileCode2, HardDrive, Plus, Plug } from '@lucide/svelte'
  import { Button, EmptyState } from './lib/ui'
  import ArtifactEditor from './lib/ArtifactEditor.svelte'
  import Launch from './lib/Launch.svelte'
  import Origins from './lib/Origins.svelte'
  import { loadArtifacts, type Artifact } from './lib/artifacts'
  import { DocumentKind, list, write, listShells } from './lib/persistence'
  import type { Shell } from './gen/artifacts/v1/artifact_pb'
  import ServerForm from './lib/ServerForm.svelte'
  import StoreExplorer from './lib/stores/StoreExplorer.svelte'

  let artifacts = $state.raw<Artifact[]>()
  let shells = $state.raw<Shell[]>([])
  let shellError = $state(false)
  listShells().then(result => shells = result).catch(() => shellError = true)
  let loadError = $state(false)
  loadArtifacts().then(rows => artifacts = rows).catch(() => loadError = true)
  type Server = { id: string; revision: number; displayName: string; endpoint: string; auth: 'none' | 'dcr'; requestedScopes: string[] }
  let servers = $state.raw<Server[]>([])
  let serverError = $state('')
  let saving = $state(false)
  list<Server>(DocumentKind.CONNECTION).then(rows => servers = rows).catch(() => serverError = 'Could not load servers.')
  let path = $state(location.pathname)
  let search = $state(location.search)
  let fragment = location.hash
  function syncLocation() {
    path = location.pathname
    search = location.search
    fragment = location.hash
  }
  let launchId = $derived(path.match(/^\/launch\/([^/]+)(?:\/|$)/)?.[1])
  let dirty = $state(false)
  let configuring = $derived(path === '/connections' || path.startsWith('/connections/'))
  let exploring = $derived(path === '/stores' || path.startsWith('/stores/'))
  let server = $derived(servers.find(item => path === `/connections/${item.id}`))
  let current = $derived(artifacts?.find(item => path === `/artifacts/${item.id}`))
  let heading = $derived(path === '/origins' ? 'Origins' : exploring ? 'Data stores' : path === '/connections' ? 'MCP servers' : path === '/connections/new' ? 'Add MCP server' :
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
    <span><HardDrive size={15} />Server storage</span>
  </nav>
</header>

<main class:exploring={exploring || !!current}>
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
    {#if path === '/origins'}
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
          <span>{item.auth === 'dcr' ? 'OAuth · DCR' : 'No auth'}</span>
          <ChevronRight size={17} />
        </a>
      {/each}
    {:else if server || path === '/connections/new'}
      {#key path}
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
  {/if}
</main>
{/if}

<style>
  header { background: var(--surface); border-bottom: 1px solid var(--border) }
  nav, .heading, a, span { display: flex; align-items: center; gap: 10px }
  nav, .heading { justify-content: space-between }
  nav { max-width: 1160px; margin: auto; padding: 18px 5% }
  nav a { font-size: 18px; font-weight: 680; letter-spacing: -.04em }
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
