<script lang="ts">
  import { untrack } from 'svelte'
  import { Plus } from '@lucide/svelte'
  import { Button, FileEditor, TextField } from './ui'
  import ItemTree from './stores/ItemTree.svelte'
  import ItemEditor from './stores/ItemEditor.svelte'
  import { readFile, type Item } from './stores/storage'
  import { initialVersion, parseRequirements, persist, type Artifact, type Version } from './artifacts'
  import { addServer, canAddServer, endpointUrl, manifestPath, privateSource, reviewManifest, sourceGroups } from './endpoints'
  import type { Shell } from '../gen/artifacts/v1/artifact_pb'
  import type { Origin } from '../gen/artifacts/v1/build_pb'
  import { listOrigins, artifacts as client } from './persistence'
  import Builds from './Builds.svelte'
  import Modules from './Modules.svelte'
  import { get } from './access'
  import Bindings from './Bindings.svelte'
  import Sharing from './Sharing.svelte'

  let { artifact, userId, artifacts, shells, updated, navigate, dirty = $bindable() }: {
    artifact?: Artifact
    userId: string
    artifacts: Artifact[]
    shells: Shell[]
    updated: (rows: Artifact[]) => void
    navigate: (path: string) => void
    dirty: boolean
  } = $props()

  let number = $state(untrack(() => artifact?.versions.length ?? 0))
  let version = $derived(artifact?.versions[number - 1])
  let configText = $state(untrack(() => JSON.stringify(version?.config ?? {}, null, 2)))
  let shellId = $state(untrack(() => version?.shellId ?? shells[0].id))
  let shell = $derived(shells.find(s => s.id === shellId))
  let { manifest, appFiles, serverFiles } = $derived(sourceGroups(version?.files))
  let endpoint = $derived(manifest && review(manifest.data))
  let compatible = $derived(shellId === 'mcp-v1' ? (manifest ? [manifest] : []) : appFiles.filter(f => shell?.entryExtensions.some(ext => f.path.endsWith(ext))))
  let path = $state(untrack(() => version?.entry))
  let settings = $state(untrack(() => !number))
  let busy = $state(false)
  let error = $state('')
  let sharedImports = $state.raw<Artifact[]>([])
  let available = $derived([...artifacts, ...sharedImports].filter(a => a.id !== artifact?.id))
  get<{ artifacts: Artifact[] }>('/access/imports')
    .then(result => sharedImports = result.artifacts)
    .catch(() => error = 'Could not load shared imports.')
  let origins = $state.raw<Origin[]>([])
  let originError = $state(false)
  let originId = $state(untrack(() => artifact?.originId ?? ''))
  let origin = $derived(origins.find(row => row.id === artifact?.originId)?.origin)
  async function resetBrowsers() {
    if (!artifact || !confirm('Clear all browser sessions and notification rules? Opening the app will start a new session.')) return
    try {
      await client.revokeBrowsers({ id: artifact.id })
      alert('Browser sessions and notification rules cleared.')
    } catch (e) { error = String(e) }
  }
  let versionChanged = $state(false)
  let library = $state(false)
  listOrigins().then(rows => origins = rows).catch(() => originError = true)

  function changed() {
    dirty = true
    versionChanged = true
  }

  async function review(data: Item['data']) {
    try {
      if (typeof data === 'string') return reviewManifest(data)
      const file = data instanceof Blob ? data : await readFile(data)
      return reviewManifest(await file.text())
    } catch {
      throw Error('Could not review artifact.json. Check the file before promotion.')
    }
  }

  function select(n: number, file?: string, configure = false) {
    if (n === number && file === path && configure === settings) return
    if (busy || (dirty && !confirm('Discard unsaved changes?'))) return
    dirty = false
    error = ''
    number = n
    configText = JSON.stringify(artifact?.versions[n - 1]?.config ?? {}, null, 2)
    path = file
    settings = configure
    originId = artifact?.originId ?? ''
    versionChanged = false
    shellId = artifact?.versions[n - 1]?.shellId ?? shells[0].id
  }

  async function write(next?: Artifact, file?: string) {
    if (busy) return
    busy = true
    error = ''
    const target = next?.versions.length === artifact?.versions.length ? number : next?.versions.length
    try {
      const rows = await persist(artifact, next)
      dirty = false
      const creating = !artifact
      updated(rows)
      if (!next) navigate('/')
      else if (creating) navigate(`/artifacts/${next.id}`)
      else if (file) {
        number = target ?? next.versions.length
        path = file
        settings = false
      }
    } catch (e) {
      error = e instanceof Error ? e.message : 'Could not save artifact.'
    } finally {
      busy = false
    }
  }

  function append(snapshot: Version, file: string) {
    if (!artifact) return
    const versions = [...artifact.versions, { ...snapshot, saved: Date.now() }]
    void write({ ...artifact, versions, originId: originId || undefined }, file)
  }

  function createServer() {
    if (!version || dirty || busy || !canAddServer(version)) return
    if (!confirm('Save a new version with artifact.json and server/hello.js? The template allows internal calls only.')) return
    append(addServer(version), manifestPath)
  }

  function edit(item?: Item) {
    if (!version) return
    if (path === manifestPath && item?.path !== path) {
      if (!confirm('Remove the MCP endpoint in a new version? Without artifact.json, the browser build can include server/ and skills/ files.')) return
    } else if (!item && !confirm(`Delete ${path} in a new version?`)) return
    const files = version.files.filter(f => f.path !== path)
    if (item) files.push(item)
    const entry = version.entry === path ? item?.path : version.entry
    if (!entry) {
      error = 'Choose another entry file in Settings before deleting this file.'
      return
    }
    const exports = { ...version.exports }
    for (const [name, file] of Object.entries(exports)) {
      if (file !== path) continue
      if (!item) {
        error = 'Remove this export in Settings before deleting the file.'
        return
      }
      exports[name] = item.path
    }
    if (files.some(f => f.path === manifestPath) && ((version.shellId !== 'mcp-v1' && privateSource(entry)) || Object.values(exports).some(privateSource))) {
      error = 'Choose a different browser entry or export in Settings before you make this source private.'
      return
    }
    append({ ...version, files, entry, exports }, item?.path ?? entry)
  }

  function submit(event: SubmitEvent & { currentTarget: HTMLFormElement }) {
    event.preventDefault()
    const data = new FormData(event.currentTarget)
    const field = (key: string) => String(data.get(key)).trim()
    if (artifact && version && !versionChanged) {
      void write({ ...artifact, originId: originId || undefined }, version.entry)
      return
    }
    const values = (key: string) => data.getAll(key).map(v => String(v).trim())
    const aliases = values('alias')
    const ids = values('artifactId')
    const pins = values('pin')
    const names = values('subpath')
    const targets = values('exportFile')
    if (new Set(aliases).size !== aliases.length || new Set(names).size !== names.length) {
      error = 'Import aliases and export subpaths must each be unique.'
      return
    }
    const imports = Object.fromEntries(aliases.map((key, i) => {
      const pin = { artifactId: ids[i], version: Number(pins[i]) }
      const requirements = available.find(a => a.id === pin.artifactId)?.versions[pin.version - 1]?.requirements
      if (!requirements || !Object.keys(requirements).length) return [key, pin]
      const bindings = Object.fromEntries(Object.keys(requirements).map(slot => [slot, field(`store:${i}:${slot}`)]))
      return [key, { ...pin, requirements, bindings }]
    }))
    let requirements
    try {
      requirements = parseRequirements(field('requirements'))
    } catch (e) {
      error = (e as Error).message
      return
    }
    const exports = Object.fromEntries(names.map((key, i) => [key, targets[i]]))
    const bindings = JSON.parse(field('bindings'))
    const accessAliases = values('accessAlias')
    const purposes = data.getAll('purpose').map(String)
    if (new Set(accessAliases).size !== accessAliases.length || accessAliases.some((alias, i) => !alias || !purposes[i]?.trim())) {
      error = 'Give each binding and imported store a unique alias and a purpose.'
      return
    }
    const selected = values('publicAccess')
    const previous = version?.access?.publicAccess ?? []
    const access = {
      ...version?.access,
      purposes: Object.fromEntries(accessAliases.map((alias, i) => [alias, purposes[i]])),
      publicAccess: [...previous.filter(alias => selected.includes(alias)), ...selected.filter(alias => !previous.includes(alias))],
    }
    let config: Record<string, unknown>
    try {
      config = JSON.parse(configText)
      if (!config || typeof config !== 'object' || Array.isArray(config)) throw Error()
    } catch {
      error = 'Artifact configuration must be a JSON object.'
      return
    }
    const appearance = {
      pageTitle: field('pageTitle') || undefined, icon: field('icon') || undefined,
      themeColor: field('themeColor'), backgroundColor: field('backgroundColor'),
    }
    const pwa = shellId === 'mcp-v1' ? undefined : data.has('pwa') ? {
      enabled: true, name: field('appName') || field('title'), shortName: field('shortName') || undefined,
      display: field('display'), notifications: data.has('notifications'),
    } : { enabled: false, name: field('title') }
    const fields = { title: field('title'), shellId: field('shellId'), entry: field('entry'), requirements, imports, exports, bindings, access, config, appearance, pwa }
    if (!shell || !shell.entryExtensions.some(ext => fields.entry.endsWith(ext))) {
      error = shell ? `Entry must end in ${shell.entryExtensions.join(' or ')}.` : 'Choose a shell.'
      return
    }
    if (manifest && ((shellId !== 'mcp-v1' && privateSource(fields.entry)) || targets.some(privateSource))) {
      error = 'Private server files cannot serve as browser entries or exports.'
      return
    }
    if (fields.entry.split('/').some(p => !p.trim() || p === '.' || p === '..')) {
      error = 'Enter a relative entry path without empty, . or .. segments.'
      return
    }
    const source = /\.[jt]s$/.test(fields.entry) ? `export function greet(name) {\n  return 'Hello, ' + name\n}\n` : shell.starterSource
    if (version) {
      const files = version.files.some(f => f.path === fields.entry)
        ? version.files : [...version.files, { path: fields.entry, data: source }]
      append({ ...version, ...fields, files }, fields.entry)
    } else void write({ id: crypto.randomUUID(), revision: 0, originId: originId || undefined, versions: [initialVersion(fields, source)] })
  }
</script>

<svelte:window onbeforeunload={event => { if (dirty) event.preventDefault() }} />
{#if artifact && version}
  <div class="toolbar">
    <label>Version
      <select disabled={busy} onchange={event => {
        const input = event.currentTarget
        const n = Number(input.value)
        select(n, artifact?.versions[n - 1]?.entry)
        input.value = String(number)
      }}>
        {#each artifact.versions.toReversed() as snapshot, index}
          {@const n = artifact.versions.length - index}
          <option value={n} selected={n === number}>v{n} · {new Date(snapshot.saved).toLocaleString()}{n === artifact.promoted ? ' · Promoted' : ''}</option>
        {/each}
      </select>
    </label>
    <span>{artifact.promoted ? `v${artifact.promoted} live` : 'Not promoted'}</span>
    <Button label="Settings" variant="secondary" onclick={() => select(number, version?.entry, true)} />
    <Sharing kind="artifact" id={artifact.id} disabled={busy} />
    {#if origin && artifact.promoted && artifact.versions[artifact.promoted - 1]?.shellId !== 'mcp-v1' && artifact.versions[artifact.promoted - 1]?.pwa?.enabled !== false}
      <a href={origin}>Open PWA</a>
    {/if}
    {#if origin}
      <Button label="Launch" variant="secondary" disabled={busy || dirty} onclick={() => navigate(`/launch/${artifact!.id}?version=${number}`)} />
    {/if}
    <Builds {artifact} {userId} {endpoint} version={number} {origin} disabled={busy || dirty} {updated} />
  </div>
  {#if endpoint}
    <div class="endpoint">
      <strong>MCP endpoint</strong>
      <code>{endpointUrl(artifact.id)}</code>
      {#await endpoint then review}
        <p><strong>v{number} · {review.external ? 'External access requested' : 'Internal only'}</strong>
          {review.summary}</p>
      {:catch reason}
        <p role="alert">{reason.message}</p>
      {/await}
      <p>Only the active promoted version serves calls. Only the owner can publish externally.
        External access requires <code>"external": true</code> in <code>artifact.json</code> and endpoint OAuth consent.
        Server changes can require fresh consent.</p>
    </div>
  {/if}
  {#if number !== artifact.versions.length}
    <p>Editing v{number}. Saving creates v{artifact.versions.length + 1} from this snapshot.</p>
  {/if}
{/if}
{#if error}<p role="alert">{error}</p>{/if}
{#key number}
  {#if settings}
    <form onsubmit={submit} oninput={event => {
      if ((event.target as HTMLInputElement).name === 'origin') dirty = true
      else changed()
    }}>
      <TextField name="title" label="Title" value={version?.title} required pattern=".*\S.*" />
      <div>
        <label>Origin
          <select name="origin" bind:value={originId} disabled={originError}>
            <option value="">Unassigned</option>
            {#each origins as row}
              <option value={row.id} disabled={!!row.artifactId && row.artifactId !== artifact?.id}>
                {row.origin}{row.artifactId && row.artifactId !== artifact?.id ? ' · In use' : ''}
              </option>
            {/each}
          </select>
        </label>
        <small>{originError ? 'Could not load origins.' : 'Applies to all versions.'}
          <button type="button" onclick={() => navigate('/origins')}>Manage origins</button>
        </small>
      </div>
      <label>Shell
        <select name="shellId" aria-label="Shell" bind:value={shellId} required onchange={() => { dirty = true; error = '' }}>
          {#if !shell}<option value={shellId} disabled>{shellId} (unavailable)</option>{/if}
          {#each shells as release}
            <option value={release.id}>{release.displayName}</option>
          {/each}
        </select>
      </label>
      {#if !artifact}
        <label>Starter
          <select bind:value={library}>
            <option value={false}>Application</option>
            <option value={true}>TypeScript library</option>
          </select>
        </label>
      {/if}
      {#key shellId + library}
        {#if version && compatible.length}
          <label>Entry file
            <select name="entry" onchange={() => dirty = true}>
              {#each compatible as file}
                <option selected={file.path === version.entry}>{file.path}</option>
              {/each}
            </select>
          </label>
        {:else if shell}
          <TextField name="entry" label="Entry file" value={library ? 'src/index.ts' : shell.defaultEntry} required
            hint={`Use ${shell.displayName} for components or .ts / .js for a library.`} />
        {/if}
      {/key}
      <fieldset>
        <legend>Appearance</legend>
        <TextField name="pageTitle" label="Page title" hint="Defaults to the artifact name. The app can change it with document.title." value={version?.appearance?.pageTitle} />
        <TextField name="icon" label="Icon file" value={(version?.appearance ?? version?.pwa)?.icon} hint="Optional PNG, WebP or SVG under assets/, e.g. assets/icon.svg." />
        <label>Theme <input type="color" name="themeColor" value={(version?.appearance ?? version?.pwa)?.themeColor ?? '#162235'} /></label>
        <label>Background <input type="color" name="backgroundColor" value={version?.appearance?.backgroundColor ?? '#ffffff'} /></label>
      </fieldset>
      {#if shellId !== 'mcp-v1'}
      <fieldset>
        <legend>Progressive web app</legend>
        <label><input type="checkbox" name="pwa" checked={version?.pwa?.enabled ?? true} /> Enable installation when promoted</label>
        <label><input type="checkbox" name="notifications" checked={version?.pwa?.enabled === true && (version.pwa.notifications === undefined || version.pwa.notifications === true)} /> Allow the installed app to request notifications and reminders</label>
        <TextField name="appName" label="App name (defaults to title)" value={version?.pwa?.name} />
        <TextField name="shortName" label="Short name" value={version?.pwa?.shortName} />
        <label>Display
          <select name="display" value={version?.pwa?.display ?? 'standalone'}>
            <option>standalone</option><option>fullscreen</option><option>minimal-ui</option><option>browser</option>
          </select>
        </label>
        <small>Install the promoted app directly from its URL on HTTPS or localhost.</small>
      </fieldset>
      {/if}
      {#if artifact && origin}
        <small>Access rules apply to the promoted version at {origin}. A reset clears browser sessions and notification rules.</small>
        <Button label="Reset browser sessions" variant="secondary" onclick={resetBrowsers} />
      {/if}
      <details>
        <summary>Artifact configuration</summary>
        <small>Public JSON for this version. Import it from <code>shell:config</code>. Keep secrets out of this file.</small>
        <FileEditor path="config.json" label="Configuration" bind:value={configText} onchange={changed} />
      </details>
      <Bindings {version} artifacts={artifacts.filter(a => a.id !== artifact?.id)} {changed} />
      <Modules artifacts={available} {version} {appFiles} {changed} />
      <footer>
        {#if artifact}
          <Button variant="danger" label="Delete artifact" disabled={busy}
            onclick={() => confirm('Delete this artifact and all versions?') && write()} />
        {/if}
        <div>
          <Button variant="secondary" label="Cancel" onclick={() => version ? select(number, version.entry) : navigate('/')} />
          <Button type="submit" disabled={!shell || busy || (!!artifact && !dirty)}
            label={!artifact ? 'Create artifact' : dirty && !versionChanged ? 'Save origin' : 'Save version'} />
        </div>
      </footer>
    </form>
  {:else if version}
    <div class="workspace">
      <aside>
        <Button label="New file" icon={Plus} variant="secondary" onclick={() => select(number)} />
        {#if canAddServer(version)}
          <Button label="Add server" variant="secondary" disabled={busy || dirty} onclick={createServer} />
        {:else if !manifest}
          <small>Without artifact.json, the browser build can include server/ and skills/ files. Declare these files in a manifest or move them before you add the template.</small>
        {/if}
        {#if appFiles.length}
          {#if serverFiles.length}<strong>Browser files</strong>{/if}
          <ItemTree objects items={appFiles} selected={path} select={item => select(number, item.path)} />
        {/if}
        {#if serverFiles.length}
          <strong>Private server source</strong>
          <small>The browser bundle excludes these files. Editors can read them. Keep secrets out of source.</small>
          <ItemTree objects items={serverFiles} selected={path} select={item => select(number, item.path)} />
        {/if}
        <small>{shells.find(s => s.id === version.shellId)?.displayName ?? version.shellId} · Entry: {version.entry}</small>
      </aside>
      {#key path}
        <ItemEditor items={version.files} item={version.files.find(f => f.path === path)}
          save={edit} remove={() => edit()} saveLabel="Save version" {busy} bind:dirty />
      {/key}
    </div>
  {/if}
{/key}

<style>
  .toolbar { display: flex; align-items: center; gap: 12px; flex-wrap: wrap; padding: 18px; border-bottom: 1px solid var(--border) }
  .endpoint { padding: 14px 18px; background: var(--plate); overflow-wrap: anywhere }
  .endpoint > code { margin-left: 8px; user-select: all }
  .endpoint p { padding: 4px 0 0 }
  span, small { color: var(--muted); overflow-wrap: anywhere }
  span { margin-right: auto; color: var(--system) }
  select { max-width: 100%; background: var(--plate); color: var(--ink); padding: 9px; border: 1px solid var(--line); border-radius: var(--radius) }
  label { min-width: 0 }
  form label { display: grid; gap: 6px }
  small button { background: none; border: none; color: var(--accent); cursor: pointer; padding: 0 }
  .workspace { display: grid; grid-template-columns: 230px minmax(0, 1fr) }
  aside { display: grid; align-content: start; gap: 8px; padding: 18px; border-right: 1px solid var(--border); grid-template-columns: minmax(0, 1fr) }
  p { padding: 12px 18px }
  [role=alert] { color: var(--danger) }
  @media (max-width: 760px) {
    .workspace { grid-template-columns: minmax(0, 1fr) }
    aside { border-right: none; border-bottom: 1px solid var(--border) }
  }
</style>
