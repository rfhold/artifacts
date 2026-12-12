<script lang="ts">
  import { parse, stringify } from 'lossless-json'
  import { onMount } from 'svelte'
  import { Plus, Pencil } from '@lucide/svelte'
  import { Button, FileEditor, TextField } from '../ui'
  import FieldInput from './FieldInput.svelte'
  import { inverseName, validate, type Schema, type Collection } from './schema'
  import type { Item, Store } from './storage'

  let { store, schema, collection, save, busy, selected, open, dirty = $bindable() }: {
    selected?: Item; open: (item: Item) => void
    store: Store; schema: Schema; collection: Collection; save: (next: Store) => void
    busy: boolean; dirty: boolean
  } = $props()
  let rows = $derived(store.items.filter(i => i.path.startsWith(collection.name + '/')))
  let fields = $derived(Object.entries(collection.schema.properties ?? {}))
  let outgoing = $derived(new Map(schema.relationships.filter(r => r.fromCollection === collection.name).map(r => [r.fromField, r])))
  let mode = $state<'table' | 'inline' | 'detail'>('table')
  let editing = $state.raw<Item>()
  let id = $state('')
  let raw = $state(false)
  let text = $state('')
  let values = $state<Record<string, string>>({})
  let error = $state('')
  let incoming = $derived(editing && mode === 'detail' ? schema.relationships
    .filter(r => r.toCollection === collection.name)
    .map(r => ({
      ...r,
      sources: store.items.filter(item => {
        if (!item.path.startsWith(r.fromCollection + '/')) return false
        const value = JSON.parse(String(item.data))[r.fromField]
        return Array.isArray(value) ? value.includes(id) : value === id
      }),
    })) : [])

  onMount(() => { if (selected) start(selected) })

  function fragments(json: string) {
    const data = parse(json)
    if (!data || typeof data !== 'object' || Array.isArray(data) || typeof JSON.parse(json) !== 'object')
      throw new Error('Fields must be a JSON object.')
    return Object.fromEntries(Object.entries(data).map(([key, value]) => [key, stringify(value)!]))
  }

  function newRecordId() {
    const alphabet = '0123456789abcdefghjkmnpqrstvwxyz'
    let candidate: string
    do {
      const bytes = crypto.getRandomValues(new Uint8Array(12))
      candidate = Array.from(bytes, byte => alphabet[byte & 31]).join('')
    } while (rows.some(row => row.path === `${collection.name}/${candidate}`))
    return candidate
  }

  function start(item?: Item, inline = false) {
    if (dirty && !confirm('Discard unsaved changes?')) return
    dirty = false
    error = ''
    editing = item
    id = item?.path.split('/')[1] ?? newRecordId()
    values = fragments(String(item?.data ?? '{}'))
    raw = false
    mode = inline ? 'inline' : 'detail'
  }

  function cancel() {
    dirty = false
    error = ''
    mode = 'table'
  }

  function serialize() {
    const entries = Object.entries(values).map(([key, value]) => {
      try { return [key, parse(value)] }
      catch { throw new Error(`${key}: invalid value.`) }
    })
    return stringify(Object.fromEntries(entries), null, 2)!
  }

  function toggle() {
    try {
      if (raw) values = fragments(text)
      else text = serialize()
      raw = !raw
      error = ''
    } catch (e) { error = String(e) }
  }

  function commit(remove = false) {
    if (remove && !confirm(`Delete ${editing?.path}?`)) return
    try {
      const path = editing?.path ?? `${collection.name}/${id}`
      const items = store.items.filter(i => i.path !== editing?.path)
      if (!remove) {
        items.push({ path, data: raw ? text : serialize() })
      }
      validate(schema, items)
      save({ ...store, schema, items })
    } catch (e) { error = String(e) }
  }

  function changed() { dirty = true; error = '' }
</script>

{#snippet input(name: string)}
  <FieldInput {name} spec={collection.schema.properties![name]} target={outgoing.get(name)?.toCollection} records={store.items} value={Object.hasOwn(values, name) ? values[name] : undefined}
    change={next => { values = { ...values, [name]: next }; changed() }} />
  {#if !collection.schema.required?.includes(name) && Object.hasOwn(values, name)}
    <button type="button" class="link" onclick={() => { delete values[name]; changed() }}>Unset</button>
  {/if}
{/snippet}

{#snippet actions()}
  <Button label="Cancel" variant="secondary" onclick={cancel} disabled={busy} />
  <Button label="Save" type="submit" disabled={busy} />
{/snippet}

<form class="rel" onsubmit={e => { e.preventDefault(); commit() }}>
  {#if mode === 'detail'}
    <div class="line">
      <h2>{editing ? 'Edit' : 'New'} record · {collection.name}</h2>
      <Button label={raw ? 'Visual' : 'JSON'} variant="secondary" onclick={toggle} />
    </div>
    <TextField label="Record ID" value={id} readonly />
    {#if raw}
      <FileEditor path="fields.json" label="Fields (JSON)" bind:value={text} onchange={changed} />
    {:else}
      {#each fields as [name, spec]}
        <div>
          <strong>{name}{collection.schema.required?.includes(name) ? ' *' : ''}</strong>
          <small>{outgoing.has(name) ? `${outgoing.get(name)?.name} → ${outgoing.get(name)?.toCollection}` : spec.type ?? 'custom'}</small>
          {@render input(name)}
        </div>
      {/each}
    {/if}
    {#each incoming as relationship}
      <div>
        <strong>{inverseName(relationship)}</strong>
        <small>← {relationship.fromCollection}.{relationship.fromField}</small>
        <div>
          {#each relationship.sources as item}
            <button type="button" class="link open" disabled={busy} onclick={() => open(item)}>{item.path}</button>
          {:else}<p>No related records</p>{/each}
        </div>
      </div>
    {/each}
    {#if error}<p role="alert">{error}</p>{/if}
    <footer>
      {#if editing}<Button label="Delete" variant="danger" disabled={busy} onclick={() => commit(true)} />{/if}
      <div>{@render actions()}</div>
    </footer>
  {:else}
    <div class="line">
      <h2>{collection.name} <small>{rows.length} records</small></h2>
      {#if mode === 'inline'}
        <div class="line">{@render actions()}</div>
      {:else}
        <Button label="New record" icon={Plus} disabled={busy} onclick={() => start()} />
      {/if}
    </div>
    <div class="scroll">
      <table>
        <thead><tr>
          <th>Record ID</th>
          {#each fields as [name, spec]}
            <th>{name}{collection.schema.required?.includes(name) ? ' *' : ''}
              <small>{outgoing.has(name) ? `→ ${outgoing.get(name)?.toCollection}` : spec.type ?? 'custom'}{collection.indexedFields.includes(name) ? ' · indexed' : ''}</small>
            </th>
          {/each}
          <th>Actions</th>
        </tr></thead>
        <tbody>
          {#each rows as row (row.path)}
            {@const data = fragments(String(row.data))}
            {@const active = mode === 'inline' && row === editing}
            <tr>
              <td>
                {#if active}<code>{id}</code>
                {:else}<button class="link open" type="button" onclick={() => start(row)}>{row.path.split('/')[1]}</button>{/if}
              </td>
              {#each fields as [name]}
                <td>
                  {#if active}{@render input(name)}
                  {:else}
                    <button class="link cell" type="button" onclick={() => start(row, true)}>
                      {Object.hasOwn(data, name) ? (data[name].startsWith('"') ? JSON.parse(data[name]) || '""' : data[name]) : '—'}
                    </button>
                  {/if}
                </td>
              {/each}
              <td>
                {#if active}<small>Editing</small>
                {:else}<button type="button" aria-label={`Edit ${row.path} inline`} onclick={() => start(row, true)}><Pencil size={15}/></button>{/if}
              </td>
            </tr>
          {:else}
            <tr><td colspan={fields.length + 2}>No records yet.</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if error}<p role="alert">{error}</p>{/if}
  {/if}
</form>

<style>
  .scroll { overflow: auto; border: 1px solid var(--border); border-radius: var(--radius) }
  table { width: 100%; border-collapse: collapse; text-align: left }
  th, td { padding: 10px; white-space: nowrap }
  th { background: var(--canvas); font-size: 13px }
  td { border-top: 1px solid var(--border) }
  td :global(.control), td :global(select) { min-width: 125px }
  small { color: var(--muted); font-weight: 400; margin-left: 6px }
  th small { display: block; margin: 3px 0 0 }
  .rel .open { color: var(--accent) }
  .rel .cell { width: 100%; max-width: 260px; display: block; overflow: hidden; text-overflow: ellipsis; text-align: left; color: var(--ink) }
</style>
