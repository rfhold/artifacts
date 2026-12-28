<script lang="ts">
  import { untrack } from 'svelte'
  import { Button, TextField } from './ui'
  import type { Artifact, Version } from './artifacts'
  import { load, type Item, type Store } from './stores/storage'
  import Purpose from './Purpose.svelte'

  let { artifacts, version, appFiles, changed }: {
    artifacts: Artifact[]
    version?: Version
    appFiles: Item[]
    changed: () => void
  } = $props()
  let imports = $state(untrack(() => Object.entries(version?.imports ?? {}).map(([alias, pin]) => ({ alias, ...pin }))))
  let exports = $state(untrack(() => Object.entries(version?.exports ?? {}).map(([name, file]) => ({ name, file }))))
  let stores = $state.raw<Store[]>()
  let storeError = $state(false)
  load().then(rows => stores = rows).catch(() => storeError = true)

  function repin(index: number, target: Artifact, number = target.promoted ?? target.versions.length) {
    imports[index] = { alias: imports[index]?.alias ?? '', artifactId: target.id, version: number }
    changed()
  }
</script>

<section>
  <header>
    <h2>Imports</h2>
    <Button label="Add import" variant="secondary" disabled={!artifacts.length} onclick={() => repin(imports.length, artifacts[0])} />
  </header>
  <p>Pin an artifact version and import it as <code>artifact:alias</code> or <code>artifact:alias/utils</code>.</p>
  {#each imports as pin, i (pin)}
    {@const source = artifacts.find(a => a.id === pin.artifactId)}
    {@const slots = Object.entries(source?.versions[pin.version - 1]?.requirements ?? {})}
    <div>
      <TextField label="Alias" name="alias" bind:value={pin.alias} required pattern="[a-zA-Z0-9_\-]+" title="Letters, digits, underscores and hyphens" />
      <label>Artifact
        <select name="artifactId" required value={pin.artifactId}
          onchange={event => repin(i, artifacts.find(a => a.id === event.currentTarget.value)!)}>
          {#if !source}<option value="">Choose a replacement</option>{/if}
          {#each artifacts as item}
            <option value={item.id}>{item.versions.at(-1)?.title}</option>
          {/each}
        </select>
      </label>
      <label>Pinned version
        <select name="pin" required value={pin.version} onchange={event => repin(i, source!, Number(event.currentTarget.value))}>
          {#each source?.versions ?? [] as snapshot, index}
            <option value={index + 1}>v{index + 1} · {snapshot.title}{source?.promoted === index + 1 ? ' · Promoted' : ''}</option>
          {/each}
        </select>
      </label>
      {#if source?.promoted && source.promoted > pin.version}
        <Button label={`Upgrade to v${source.promoted}`} variant="secondary" onclick={() => repin(i, source)} />
      {/if}
      <Button label="Remove" variant="secondary" onclick={() => { imports.splice(i, 1); changed() }} />
    </div>
    {#if slots.length}
      <fieldset>
        <legend>Store access for {pin.alias || 'this import'} · v{pin.version}</legend>
        <small>Review permissions and choose a store for each slot. Changing the pin clears these choices.</small>
        {#if slots.some(([, spec]) => spec.kind === 'relational')}
          <small>Each required collection must have a string field named <code>artifactId</code>.</small>
        {/if}
        {#each slots as [slot, spec]}
          {@const choices = stores?.filter(store => store.kind === spec.kind &&
            (spec.collections ?? []).every(name => store.schema?.collections.some(c =>
              c.name === name && c.schema.properties?.artifactId?.type === 'string')))}
          {@const selected = pin.bindings?.[slot]}
          <label>{slot} · {spec.kind}{spec.collections?.length ? ` (${spec.collections.join(', ')})` : ''} · {spec.access.join(', ')}
            <select name={`store:${i}:${slot}`} required>
              <option value="">{storeError ? 'Could not load stores' : !choices ? 'Loading stores…' :
                !choices.length ? 'No compatible stores' : 'Choose a store'}</option>
              {#each choices ?? [] as store}
                <option value={store.id} selected={selected === store.id}>{store.name} · {store.id}</option>
              {/each}
            </select>
          </label>
          <Purpose {version} alias={`dep.${pin.alias}.${slot}`} store />
          {#if selected && choices && !choices.some(store => store.id === selected)}
            <small>Previously selected store {selected} is unavailable or incompatible.</small>
          {/if}
        {/each}
      </fieldset>
    {/if}
  {/each}
</section>
<section>
  <header>
    <h2>Exports</h2>
    <Button label="Add export" variant="secondary" disabled={!version} onclick={() => {
      if (version) exports.push({ name: '', file: version.entry })
      changed()
    }} />
  </header>
  <p>The entry file is exported by default. Use <code>.</code> to override it or name a subpath like <code>utils</code>.</p>
  <label>Store requirements (JSON)
    <small>Importers must map each slot to a store. Use create, read or update. Only relational stores need collections.</small>
    <code>{'{"notes":{"kind":"relational","collections":["notes"],"access":["read"]},"files":{"kind":"objects","access":["create"]}}'}</code>
    <textarea name="requirements" rows="6" required spellcheck="false" value={JSON.stringify(version?.requirements ?? {}, null, 2)}></textarea>
  </label>
  {#each exports as entry, i (entry)}
    <div>
      <TextField label="Subpath" name="subpath" bind:value={entry.name} required pattern="\.|[a-zA-Z0-9_\-]+(\/[a-zA-Z0-9_\-]+)*" />
      <label>Export file
        <select name="exportFile" required bind:value={entry.file}>
          {#each appFiles as file}<option value={file.path}>{file.path}</option>{/each}
        </select>
      </label>
      <Button label="Remove" variant="secondary" onclick={() => { exports.splice(i, 1); changed() }} />
    </div>
  {/each}
</section>

<style>
  section { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; border-top: 1px solid var(--border); padding-top: 16px }
  header, div { display: flex; gap: 10px; align-items: end; flex-wrap: wrap }
  header { justify-content: space-between; align-items: center }
  label, div :global(label) { display: grid; gap: 6px; flex: 1 1 140px; min-width: 0 }
  fieldset { display: grid; gap: 10px; min-width: 0; margin: 0 }
  small { color: var(--muted) }
  code, label { overflow-wrap: anywhere }
  textarea { font-family: var(--mono); resize: vertical }
  select, textarea { min-width: 0; max-width: 100%; color: var(--ink); background: var(--plate); padding: 9px; border: 1px solid var(--line); border-radius: var(--radius) }
</style>
