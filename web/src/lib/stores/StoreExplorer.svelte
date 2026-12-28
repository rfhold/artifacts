<script lang="ts">
  import { onMount } from 'svelte'
  import { Database, FolderTree, Plus, Table2 } from '@lucide/svelte'
  import { Button, TextField } from '../ui'
  import Sharing from '../Sharing.svelte'
  import ItemTree from './ItemTree.svelte'
  import ItemEditor from './ItemEditor.svelte'
  import SchemaEditor from './SchemaEditor.svelte'
  import Records from './Records.svelte'
  import { schemaFor } from './schema'
  import './relational.css'
  import { commit, load, loadItems, type Store, type Item } from './storage'

  let { path, navigate, dirty = $bindable() }: {
    path: string; navigate: (path: string) => void; dirty: boolean
  } = $props()
  let stores = $state.raw<Store[]>()
  let store = $derived(stores?.find(s => path === `/stores/${s.id}`) ?? stores?.[0])
  let creating = $derived(path === '/stores/new' || !store)
  let selected = $state.raw<Item>()
  let schema = $derived(store?.kind === 'relational' ? schemaFor(store) : undefined)
  let current = $state('')
  let collection = $derived(schema?.collections.find(c => c.name === current) ?? schema?.collections[0])
  let designing = $state(false)
  let editorVersion = $state(0)
  let busy = $state(false)
  let error = $state('')
  let kind = $state<Store['kind']>('objects')
  let name = $state('')

  onMount(() => {
    load().then(result => stores = result).catch(() => error = 'Could not load stores.')
  })

  $effect(() => {
    const target = store
    if (creating || !target || target.loadedItems) return
    let disposed = false
    selected = undefined
    designing = false
    error = ''
    loadItems(target).then(loaded => {
      if (!disposed) stores = stores?.map(s => s === target ? loaded : { ...s, loadedItems: undefined, items: [] })
    }).catch(reason => {
      if (!disposed) error = String(reason)
    })
    return () => { disposed = true }
  })

  function select(item?: Item) {
    if (dirty && !confirm('Discard unsaved changes?')) return false
    dirty = false
    selected = item
    editorVersion++
    error = ''
    return true
  }

  async function write(next: Store, item?: Item, remove = false) {
    busy = true
    error = ''
    try {
      stores = await commit(next, remove)
      designing = false
      editorVersion++
      dirty = false
      selected = stores.find(s => s.id === next.id)?.items.find(i => i.path === item?.path)
      name = ''
      if (remove) navigate('/stores')
      else if (!next.revision) navigate(`/stores/${next.id}`)
    } catch (err) {
      error = err instanceof Error ? err.message : 'Unable to save changes.'
    } finally {
      busy = false
    }
  }

  function edit(item?: Item) {
    if (!store || (!item && !confirm(`Delete ${selected?.path}?`))) return
    const items = store.items.filter(i => i.path !== selected?.path)
    if (item) items.push(item)
    void write({ ...store, items }, item)
  }
</script>

<svelte:window onbeforeunload={event => { if (dirty) event.preventDefault() }} />
<div class="heading">
  <h1>Data stores</h1>
  {#if !creating}
    {#if store}
      <Sharing kind="store" id={store.id} disabled={busy || dirty} saved={() => location.reload()} />
    {/if}
    <Button label="New store" variant={store ? 'secondary' : 'primary'} icon={Plus} disabled={busy} onclick={() => select() && navigate('/stores/new')} />
  {/if}
</div>
{#if error}<p role="alert">{error}</p>{/if}
{#if stores && creating}
  <form onsubmit={event => {
    event.preventDefault()
    void write({ name: name.trim(), kind, id: crypto.randomUUID(), items: [], revision: 0 })
  }}>
    <h2>New store</h2>
    <TextField label="Store name" bind:value={name} required pattern=".*\S.*" />
    <fieldset>
      <legend>Store type</legend>
      <label><input type="radio" bind:group={kind} value="objects" /><FolderTree size={18} />Objects</label>
      <label><input type="radio" bind:group={kind} value="relational" /><Table2 size={18} />Relational</label>
    </fieldset>
    <footer>
      <div>
        {#if stores.length}
          <Button label="Cancel" variant="secondary" onclick={() => navigate('/stores')} />
        {/if}
        <Button label="Create store" type="submit" disabled={busy} />
      </div>
    </footer>
  </form>
{:else if stores && store}
  {@const objects = store.kind === 'objects'}
  <section>
    <aside>
      <label><Database size={16} />Store
        <select value={store.id} disabled={busy} onchange={event => {
          if (select()) navigate(`/stores/${event.currentTarget.value}`)
          else event.currentTarget.value = store!.id
        }}>
          {#each stores as entry}
            <option value={entry.id}>{entry.name}</option>
          {/each}
        </select>
      </label>
      {#if !store.loadedItems}
        {#if !error}<p>Loading items…</p>{/if}
      {:else if schema}
        <div class="actions">
          <h2>Collections</h2>
          <Button label="Edit schema" variant="secondary" disabled={busy}
            onclick={() => { if (select()) designing = true }} />
        </div>
        <div class="tree">
          {#each schema.collections as c}
            <button type="button" class="collection" aria-current={!designing && collection === c} disabled={busy}
              onclick={() => { if (select()) { current = c.name; designing = false } }}>
              <Table2 size={16} />{c.name}
              <small>{store.items.filter(i => i.path.startsWith(c.name + '/')).length}</small>
            </button>
          {:else}<p>Define a collection to start adding records.</p>{/each}
        </div>
      {:else}
      <div class="actions">
        <h2>Files</h2>
        <Button label="New file" icon={Plus} variant="secondary"
          disabled={busy} onclick={() => select()} />
      </div>
      <div class="tree">
        <ItemTree items={store.items} {objects} selected={selected?.path} select={item => !busy && select(item)} />
        {#if !store.items.length}
          <p>Use / in file paths to create folders.</p>
        {/if}
      </div>
      {/if}
      {#if store.loadedItems && !store.items.length}
        <Button label="Delete store" variant="danger" disabled={busy}
          onclick={() => { if (store && confirm(`Delete ${store.name}?`)) void write(store, undefined, true) }} />
      {/if}
    </aside>
    {#if store.loadedItems}
    {#key editorVersion}
      {#if schema && (designing || !collection)}
        <SchemaEditor {store} {schema} {busy} bind:dirty cancel={() => { if (select()) designing = false }}
          save={next => write({ ...store!, schema: next })} />
      {:else if schema && collection}
        <Records {store} {collection} {schema} {busy} {selected} bind:dirty save={write}
          open={item => { if (select(item)) current = item.path.split('/')[0] }} />
      {:else}
        <ItemEditor items={store.items} item={selected} save={edit} remove={() => edit()} {busy} bind:dirty />
      {/if}
    {/key}
    {/if}
  </section>
{/if}

<style>
  .heading, .actions, label, fieldset {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .heading, .actions { justify-content: space-between; margin-bottom: 18px }
  .actions { margin-top: 24px }
  .actions h2 { font-size: 14px }
  form, section {
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--panel-radius);
  }
  form { max-width: 600px; margin: auto }
  fieldset { margin: 0; padding: 0; border: none }
  legend { padding: 0; margin-bottom: 8px }
  fieldset label {
    padding: 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    flex: 1;
    cursor: pointer;
  }
  fieldset label:has(:checked) { border-color: var(--accent); background: var(--tint) }
  input { accent-color: var(--accent) }
  section { display: grid; grid-template-columns: 295px minmax(0, 1fr) }
  aside { padding: 20px; min-width: 0; border-right: 1px solid var(--border) }
  select {
    flex: 1;
    min-width: 0;
    padding: 8px;
    border-radius: var(--radius);
    border: 1px solid var(--line);
    background: var(--plate);
  }
  .tree { max-height: 55vh; overflow: auto; padding: 5px }
  .collection { display: flex; align-items: center; gap: 10px; border: 0; border-radius: var(--radius); background: none; padding: 10px; width: 100%; overflow-wrap: anywhere; cursor: pointer }
  .collection:hover, .collection[aria-current="true"] { color: var(--accent); background: var(--tint) }
  small { margin-left: auto }
  p { margin-bottom: 18px }
  [role="alert"] { color: var(--danger) }
  @media (max-width: 800px) {
    section { grid-template-columns: minmax(0, 1fr) }
    aside { border: none; border-bottom: 1px solid var(--border) }
    .tree { max-height: 28vh }
    h1 { flex-basis: 100% }
  }
</style>
