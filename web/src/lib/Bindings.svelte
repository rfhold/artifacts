<script lang="ts">
  import { untrack } from 'svelte'
  import type { Artifact, Version, ServerBinding } from './artifacts'
  import { endpointBinding, manifestPath, uuidPattern } from './endpoints'
  import { listConnections } from './persistence'
  import { Button } from './ui'
  import Purpose from './Purpose.svelte'

  let { version, artifacts, changed }: { version?: Version; artifacts: Artifact[]; changed: () => void } = $props()
  const targetsId = $props.id()
  let targets = $derived(artifacts.filter(a => a.promoted &&
    a.versions[a.promoted - 1]?.files.some(f => f.path === manifestPath)))
  let rows = $state<ServerBinding[]>(untrack(() => structuredClone(version?.bindings ?? [])))
  let servers = $state<{ id: string; name: string }[]>([])
  let error = $state(false)
  const names = ['Discover', 'List tools', 'Call tools', 'List resources', 'List templates', 'Read resources',
    'Subscribe', 'List events', 'Stream events', 'List prompts', 'Get prompts', 'Complete', 'Ping',
    'List skills', 'Get skill']
  const split = (s: string) => s.split(',').map(item => item.trim()).filter(Boolean)
  listConnections().then(connections => {
    servers = connections.map(c => ({ id: c.id, name: c.target.value?.displayName || c.id }))
  }).catch(() => error = true)
</script>

<section>
  <header>
    <strong>MCP bindings</strong>
    <Button label="Bind server" variant="secondary" onclick={() => {
      rows.push({ alias: '', connectionId: '', operations: [] })
      changed()
    }} />
  </header>
  <small>Only selected operations are available to this version.</small>
  {#if error}<p role="alert">Could not load MCP servers.</p>{/if}
  <datalist id={targetsId}>
    {#each targets as target}
      <option value={target.id}>{target.versions[target.promoted! - 1].title}</option>
    {/each}
  </datalist>
  {#each rows as row, i (row)}
    {@const other = row.connectionId.startsWith('endpoint:')}
    <fieldset>
      <header>
        <label>Alias<input required pattern="[A-Za-z0-9_.\-]+" bind:value={row.alias} /></label>
        <label>Server
          <select required value={other ? 'endpoint:' : row.connectionId}
            onchange={event => { row.connectionId = event.currentTarget.value; changed() }}>
            <option value="">Select server</option>
            <option value="self">This artifact’s endpoint (self)</option>
            <option value="endpoint:">Another artifact’s endpoint</option>
            {#if row.connectionId && !endpointBinding(row.connectionId) && !servers.some(s => s.id === row.connectionId)}
              <option value={row.connectionId}>{row.connectionId} (unavailable)</option>
            {/if}
            {#each servers as server}<option value={server.id}>{server.name}</option>{/each}
          </select>
        </label>
        <Button label="Remove" variant="secondary" onclick={() => { rows.splice(i, 1); changed() }} />
      </header>
      {#if other}
        <label>Endpoint artifact UUID
          <input required pattern={uuidPattern} list={targetsId} value={row.connectionId.slice('endpoint:'.length)}
            title="Use a lowercase UUID with hyphens" placeholder="xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx"
            oninput={event => row.connectionId = `endpoint:${event.currentTarget.value}`} />
        </label>
        <small>Choose a promoted artifact or paste its lowercase UUID.</small>
      {:else if row.connectionId === 'self' && !version?.files.some(f => f.path === manifestPath)}
        <p>This version has no artifact.json. Use Add server in the file editor to create an endpoint.</p>
      {/if}
      {#if endpointBinding(row.connectionId)}
        <p class="consent">
          <strong>Caller consent required.</strong>
          Each caller needs view access to the active promoted endpoint.
          {#if other}
            Cross-artifact calls cannot use the target’s stores, MCP connections or event streams.
          {:else}
            The caller must approve delegated access to stores and connections. Server changes can require fresh consent.
          {/if}
          Limit operations and tool names to the stated purpose.
        </p>
      {/if}
      <Purpose {version} alias={row.alias} store={row.connectionId === 'artifacts'} />
      <label class="check"><input type="checkbox" checked={row.operations.length === names.length}
        onchange={e => { row.operations = e.currentTarget.checked ? names.map((_, i) => i + 1) : []; changed() }} />
        All operations
      </label>
      <div>
        {#each names as name, index}
          <label class="check"><input type="checkbox" value={index + 1} bind:group={row.operations} />{name}</label>
        {/each}
      </div>
      <label>Tool names<input placeholder="All tools" value={row.tools?.join(', ')} oninput={e => row.tools = split(e.currentTarget.value)} /></label>
      <label>Resource URI prefixes<input placeholder="All resources" value={row.resourcePrefixes?.join(', ')} oninput={e => row.resourcePrefixes = split(e.currentTarget.value)} /></label>
      <small>Separate entries with commas. Blank allows all for selected operations.</small>
      <small>Skill manifests and files use the same URI prefixes, such as <code>skill://manage-tasks/</code>. To read instructions and references, select Get skill and Read resources.</small>
      <label>Tool and event constraints
        <textarea rows="3" value={row.constraints?.join('\n')} oninput={e => row.constraints = e.currentTarget.value.split('\n').filter(line => line.trim())}></textarea>
      </label>
      <small>One JSON object per line with method, name and arguments. When present, only matching calls and event streams are allowed and = before a resource URI means an exact match.</small>
      {#if row.connectionId === 'artifacts'}
        <small>For public access, select Call tools. List only store tools and explicit prefixes such as <code>artifacts://stores/&lt;store-id&gt;/</code>.</small>
      {/if}
    </fieldset>
  {/each}
  <input type="hidden" name="bindings" value={JSON.stringify(rows)} />
</section>

<style>
  section, fieldset, label { display:grid; gap:10px; min-width:0 }
  header, .check { display:flex; gap:10px; align-items:center; flex-wrap:wrap }
  header { justify-content:space-between; align-items:end }
  header label { flex:1; min-width:120px }
  fieldset { border:1px solid var(--border); border-radius:var(--radius); padding:14px; margin:0 }
  div { display:grid; grid-template-columns:repeat(auto-fit,minmax(150px,1fr)); gap:8px }
  input:not([type=checkbox]),select { padding:9px; background:var(--plate); color:var(--ink); border:1px solid var(--line); border-radius:var(--radius); min-width:0 }
  small { color:var(--muted) }
  .consent { padding:12px; border-left:3px solid var(--system); background:var(--tint) }
  .consent strong { color:var(--ink) }
  .check { font-weight:400; font-size:14px }
</style>
