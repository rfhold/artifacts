<script lang="ts">
  import { parse, stringify } from 'lossless-json'
  import type { Field } from './schema'
  import type { Item } from './storage'
  import FieldInput from './FieldInput.svelte'

  let { name, spec, value, change, records = [], target }: {
    target?: string
    records?: Item[]
    name: string; spec: Field; value?: string; change: (value: string) => void
  } = $props()
  let type = $derived(spec.type)
  let parsed = $derived.by(() => {
    try { return value === undefined ? undefined : parse(value) }
    catch { return undefined }
  })
  function update(key: string, next: string) {
    const data = parsed ?? (type === 'array' ? [] : {})
    if (typeof data !== 'object') return
    const child = next === '' ? null : parse(next)
    change(stringify(Array.isArray(data)
      ? data.with(Number(key), child)
      : { ...data, [key]: child })!)
  }
</script>

{#if target}
  {@const options = records.filter(r => r.path.startsWith(target + '/')).map(r => r.path.split('/')[1])}
  {#if type === 'array'}
    {@const selected = Array.isArray(parsed) ? parsed : []}
    <fieldset>
      <legend>{target}</legend>
      {#each options as id}
        <label><input type="checkbox" checked={selected.includes(id)} onchange={e =>
          change(JSON.stringify(e.currentTarget.checked ? [...selected, id] : selected.filter(v => v !== id)))}
        /> {id}</label>
      {:else}<p>No records available</p>{/each}
      {#if !value}<button type="button" class="link" onclick={() => change('[]')}>Set empty list</button>{/if}
    </fieldset>
  {:else}
    <select aria-label={name} value={parsed ?? ''} onchange={e => change(JSON.stringify(e.currentTarget.value))}>
      <option value="" disabled>Choose {target}…</option>
      {#each options as id}<option value={id}>{id}</option>{/each}
    </select>
  {/if}
{:else if spec.enum}
  <select aria-label={name} {value} onchange={e => change(e.currentTarget.value)}>
    <option value={undefined} disabled>Choose…</option>
    {#each spec.enum as option}<option value={JSON.stringify(option)}>{String(option)}</option>{/each}
  </select>
{:else if type === 'boolean'}
  <select aria-label={name} {value} onchange={e => change(e.currentTarget.value)}>
    <option value={undefined} disabled>Choose…</option>
    <option value="true">True</option><option value="false">False</option>
  </select>
{:else if type === 'number' || type === 'integer'}
  <input class="control" aria-label={name} type="number" step={type === 'integer' ? 1 : 'any'}
    value={value ?? ''} oninput={e => change(e.currentTarget.value)} />
{:else if type === 'string'}
  <input class="control" aria-label={name} value={typeof parsed === 'string' ? parsed : ''}
    oninput={e => change(JSON.stringify(e.currentTarget.value))} />
{:else if type === 'null'}
  <button type="button" class="link" onclick={() => change('null')}>{value ? 'null' : 'Set null'}</button>
{:else if type === 'object' && spec.properties && Object.keys(spec.properties).length}
  <fieldset>
    {#each Object.entries(spec.properties) as [key, child]}
      <div>{key}
        <FieldInput name={`${name}.${key}`} spec={child}
          value={stringify((parsed as Record<string, unknown>)?.[key])} change={next => update(key, next)} />
      </div>
    {/each}
  </fieldset>
{:else if type === 'array' && spec.items?.type}
  {@const list = Array.isArray(parsed) ? parsed : []}
  {#each list as entry, i}
    <FieldInput name={`${name}.${i}`} spec={spec.items} value={stringify(entry)} change={next => update(String(i), next)} />
    <button type="button" class="link" onclick={() => change(stringify(list.filter((_, j) => j !== i))!)}>Remove</button>
  {/each}
  <button type="button" class="link" onclick={() => change(stringify([...list, null])!)}>Add item</button>
  {#if !value}<button type="button" class="link" onclick={() => change('[]')}>Set empty list</button>{/if}
{:else}
  <textarea aria-label={name} class="control" placeholder="JSON" value={value ?? ''} oninput={e => change(e.currentTarget.value)}></textarea>
{/if}
