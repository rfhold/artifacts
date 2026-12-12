<script lang="ts">
  import { untrack } from 'svelte'
  import { Button, TextField } from './ui'
  import type { Artifact, Version } from './artifacts'

  let { artifacts, version, changed }: {
    artifacts: Artifact[]
    version?: Version
    changed: () => void
  } = $props()
  let imports = $state(untrack(() => Object.entries(version?.imports ?? {}).map(([alias, pin]) => ({ alias, ...pin }))))
  let exports = $state(untrack(() => Object.entries(version?.exports ?? {}).map(([name, file]) => ({ name, file }))))
</script>

<section>
  <header>
    <h2>Imports</h2>
    <Button label="Add import" variant="secondary" disabled={!artifacts.length} onclick={() => {
      imports.push({ alias: '', artifactId: artifacts[0].id, version: artifacts[0].promoted ?? artifacts[0].versions.length })
      changed()
    }} />
  </header>
  <p>Pin an artifact version and import it as <code>artifact:alias</code> or <code>artifact:alias/utils</code>.</p>
  {#each imports as pin, i (pin)}
    {@const source = artifacts.find(a => a.id === pin.artifactId)}
    <div>
      <TextField label="Alias" name="alias" bind:value={pin.alias} required pattern="[a-zA-Z0-9_\-]+" title="Letters, digits, underscores and hyphens" />
      <label>Artifact
        <select name="artifactId" required value={pin.artifactId} onchange={event => {
          pin.artifactId = event.currentTarget.value
          const target = artifacts.find(a => a.id === pin.artifactId)!
          pin.version = target.promoted ?? target.versions.length
        }}>
          {#each artifacts as item}
            <option value={item.id}>{item.versions.at(-1)?.title}</option>
          {/each}
        </select>
      </label>
      <label>Pinned version
        <select name="pin" required bind:value={pin.version}>
          {#each source?.versions ?? [] as snapshot, index}
            <option value={index + 1}>v{index + 1} · {snapshot.title}{source?.promoted === index + 1 ? ' · Promoted' : ''}</option>
          {/each}
        </select>
      </label>
      <Button label="Remove" variant="secondary" onclick={() => { imports.splice(i, 1); changed() }} />
    </div>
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
  {#each exports as entry, i (entry)}
    <div>
      <TextField label="Subpath" name="subpath" bind:value={entry.name} required pattern="\.|[a-zA-Z0-9_\-]+(\/[a-zA-Z0-9_\-]+)*" />
      <label>Export file
        <select name="exportFile" required bind:value={entry.file}>
          {#each version?.files ?? [] as file}<option value={file.path}>{file.path}</option>{/each}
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
  select { min-width: 0; background: var(--surface); padding: 9px; border: 1px solid var(--border); border-radius: var(--radius) }
</style>
