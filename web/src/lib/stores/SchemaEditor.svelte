<script lang="ts">
  import { untrack } from 'svelte'
  import { Plus, Trash2 } from '@lucide/svelte'
  import { Button, FileEditor, TextField } from '../ui'
  import { cardinalities, collection, inverseName, referenceField, types, validate, type Schema, type Collection, type Field, type Relationship } from './schema'
  import type { Store } from './storage'

  let { schema, store, save, cancel, busy, dirty = $bindable() }: {
    schema: Schema; store: Store; save: (schema: Schema) => void; cancel: () => void
    busy: boolean; dirty: boolean
  } = $props()

  type DraftField = {
    relationship?: Relationship
    name: string; spec: Field; required: boolean; indexed: boolean; children: DraftField[]
  }

  function draftFields(schema: Field, indexes: string[] = []): DraftField[] {
    return Object.entries(schema.properties ?? {}).map(([name, spec]) => ({
      name, spec, required: !!schema.required?.includes(name), indexed: indexes.includes(name),
      children: draftFields(spec),
    }))
  }
  function visual(input: Schema) {
    return input.collections.map(c => ({
      ...c,
      fields: draftFields(c.schema, c.indexedFields).map(field => ({
        ...field, relationship: input.relationships.find(r => r.fromCollection === c.name && r.fromField === field.name),
      })),
    }))
  }
  const initial = untrack(() => $state.snapshot(schema))
  let groups = $state(visual(initial.collections.length ? initial : { ...initial, collections: [collection()] }))
  let relationships = $derived(groups.flatMap(group => group.fields.flatMap(field => field.relationship
    ? [{ ...field.relationship, fromCollection: group.name, fromField: field.name }] : [])))
  let raw = $state(false)
  let text = $state('')
  let error = $state('')

  function objectSpec(spec: Field, fields: DraftField[]): Field {
    const names = fields.map(f => f.name)
    if (names.some(n => !n.trim()) || new Set(names).size !== names.length)
      throw new Error('Enter distinct field names.')
    const extra = spec.required?.filter(key => !Object.hasOwn(spec.properties ?? {}, key)) ?? []
    const required = [...new Set([...extra, ...fields.filter(f => f.required).map(f => f.name)])]
    const properties = Object.fromEntries(fields.map(f => [f.name,
      f.spec.type === 'object' && (f.spec.properties || f.children.length) ? objectSpec(f.spec, f.children) : f.spec]))
    return { ...spec, properties, required }
  }

  function build(): Schema {
    if (raw) return JSON.parse(text)
    const collections = groups.map(({ name, schema, fields }): Collection => {
      return { name, schema: objectSpec(schema, fields), indexedFields: fields.filter(f => f.indexed).map(f => f.name) }
    })
    const next = $state.snapshot({ collections, relationships })
    for (const r of next.relationships) if (!r.inverse) delete r.inverse
    return next
  }

  function apply(submit: boolean) {
    try {
      const next = build()
      error = ''
      if (submit) {
        validate(next, store.items)
        save(next)
      } else {
        if (raw) {
          validate(next, [])
          groups = visual(next)
        } else text = JSON.stringify(next, null, 2)
        raw = !raw
      }
    } catch (e) { error = String(e) }
  }

  function changed() { dirty = true; error = '' }
  function simple(spec: Field) {
    return typeof spec === 'object' && typeof spec.type === 'string' && types.includes(spec.type)
  }
</script>

{#snippet fieldRows(fields: DraftField[], source?: string)}
        {#each fields as field, j (field)}
          <div class="line field">
            <TextField label="Field name" bind:value={field.name} placeholder="title" required />
            <label>Type
              <select aria-label="Type" disabled={!!field.relationship} value={simple(field.spec) ? field.spec.type : 'custom'}
                onchange={e => {
                  const type = e.currentTarget.value
                  field.spec = type === 'array' ? { type, items: { type: 'string' } } : { type }
                  field.children = []
                  changed()
                }}>
                {#if !simple(field.spec)}<option disabled value="custom">Custom</option>{/if}
                {#each types as type}<option>{type}</option>{/each}
              </select>
            </label>
            <label><input type="checkbox" bind:checked={field.required} /> Required</label>
            {#if field.spec.type === 'array' && !field.relationship}
              <label>Item type
                <select aria-label="Item type" value={field.spec.items?.type ?? 'custom'}
                  onchange={e => { field.spec.items = { type: e.currentTarget.value }; changed() }}>
                  <option disabled value="custom">Custom</option>
                  {#each types as type}<option>{type}</option>{/each}
                </select>
              </label>
            {/if}
            {#if source !== undefined}
              <label><input type="checkbox" bind:checked={field.indexed} /> Indexed</label>
              {#if field.spec.type === 'string' || (field.spec.type === 'array' && field.spec.items?.type === 'string')}
                <label><input type="checkbox" checked={!!field.relationship} onchange={e => {
                  field.relationship = e.currentTarget.checked ? {
                    name: field.name.replace(/Ids?$/, '') || field.name, fromCollection: source, fromField: field.name,
                    toCollection: groups.find(g => g.name !== source)?.name ?? source,
                    cardinality: field.spec.type === 'array' ? 'many-to-many' : 'many-to-one',
                  } : undefined
                  changed()
                }} /> Relationship</label>
              {/if}
            {/if}
            <button type="button" aria-label="Remove field" onclick={() => { fields.splice(j, 1); changed() }}><Trash2 size={16}/></button>
          </div>
          {#if field.relationship}
            {@const r = field.relationship}
            <fieldset>
              <legend>{source}.{field.name}</legend>
              <div class="line">
                <TextField label="Relationship name" bind:value={r.name} required />
                <label>Target collection
                  <select aria-label="Target collection" bind:value={r.toCollection} required>
                    {#each groups as g}<option value={g.name}>{g.name}</option>{/each}
                  </select>
                </label>
                <label>Cardinality
                  <select aria-label="Cardinality" value={r.cardinality} onchange={e => {
                    const next = e.currentTarget.value as Relationship['cardinality']
                    if (next.endsWith('-many') !== r.cardinality.endsWith('-many')) field.spec = referenceField(next)
                    r.cardinality = next
                    changed()
                  }}>
                    {#each cardinalities as kind}<option>{kind}</option>{/each}
                  </select>
                </label>
                <TextField label="Inverse name" placeholder={`${source}.${r.name}`} hint="Optional"
                  value={r.inverse ?? ''} oninput={e => r.inverse = e.currentTarget.value} />
              </div>
            </fieldset>
          {:else if field.spec.type === 'object'}
            <fieldset><legend>{field.name || 'Object'}</legend>{@render fieldRows(field.children)}</fieldset>
          {/if}
        {/each}
        <Button label={source === undefined ? 'Add nested field' : 'Add field'} icon={Plus} variant="secondary" onclick={() => {
          fields.push({ name: '', spec: { type: 'string' }, required: false, indexed: false, children: [] }); changed()
        }} />
{/snippet}

<form class="rel" oninput={changed} onsubmit={e => { e.preventDefault(); apply(true) }}>
  <div class="line">
    <h2>Store schema</h2>
    <Button label={raw ? 'Visual' : 'JSON'} variant="secondary" onclick={() => apply(false)} />
  </div>
  {#if raw}
    <FileEditor path="schema.json" label="Schema" bind:value={text} onchange={changed} />
  {:else}
    {#each groups as group, i (group)}
      <fieldset>
        <div class="line">
          <TextField label="Collection name" bind:value={group.name} placeholder="posts" required />
          <button type="button" aria-label="Remove collection" onclick={() => { groups.splice(i, 1); changed() }}><Trash2 size={16}/></button>
        </div>
        {@render fieldRows(group.fields, group.name)}
      </fieldset>
    {/each}
    <div><Button label="Add collection" icon={Plus} variant="secondary" onclick={() => {
      groups.push(...visual({ collections: [collection()], relationships: [] })); changed()
    }} /></div>
    <h2>Relationships</h2>
    {#each relationships as r}
      <div>
        <strong>{r.name}</strong> · {r.cardinality}
        <p>{r.fromCollection}.{r.fromField} → {r.toCollection}.id · inverse: {inverseName(r)}</p>
      </div>
    {:else}
      <p>Enable Relationship on a string or string array field to link records.</p>
    {/each}
  {/if}
  {#if error}<p role="alert">{error}</p>{/if}
  <footer><div>
    {#if schema.collections.length}<Button label="Cancel" variant="secondary" onclick={cancel} />{/if}
    <Button label="Save schema" type="submit" disabled={busy} />
  </div></footer>
</form>
