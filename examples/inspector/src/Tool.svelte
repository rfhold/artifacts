<script>
  import { args, json, parse } from './protocol'

  let { tool, call } = $props()
  let schema = $derived(tool.inputSchema ?? {})
  let fields = $derived(Object.entries(schema.properties ?? {}).map(([name, spec]) => ({
    name, spec, required: schema.required?.includes(name),
    options: spec.enum ?? (spec.type === 'boolean' ? [true, false] : null),
    text: spec.type === 'string' && !spec.enum
  })))
  let raw = $state(false)
  let source = $state('{}')
  let form = $state()
  let error = $state('')
  let values = $state({})

  function read() {
    if (raw) return args(source)
    const data = new FormData(form)
    const result = Object.create(null)
    for (const { name, text, required } of fields) {
      const input = data.get(name)
      if (!input && !required) continue
      if (!input && !text) continue
      try {
        result[name] = text ? input : parse(input)
      } catch (e) {
        throw Error(`${name}: ${e.message}`)
      }
    }
    return result
  }

  function toggle() {
    error = ''
    try {
      if (raw) {
        const next = args(source)
        if (Object.keys(next).some(key => !fields.some(f => f.name === key))) {
          throw Error('The form cannot represent extra properties. Use JSON to keep them.')
        }
        values = next
      } else source = json(read())
      raw = !raw
    } catch (e) { error = String(e) }
  }

  function submit(event) {
    event.preventDefault()
    error = ''
    try { call('tools/call', { name: tool.name, arguments: read() }) }
    catch (e) { error = String(e) }
  }
</script>

<h2>{tool.name}</h2>
<p>{tool.description ?? tool.title ?? ''}</p>
<details><summary>Tool schema</summary><pre>{json(tool)}</pre></details>
<form bind:this={form} onsubmit={submit}>
  <div class="row">
    <strong>Arguments</strong>
    <button type="button" onclick={toggle}>{raw ? 'Use form' : 'Edit JSON'}</button>
  </div>
  {#if raw}
    <textarea aria-label="Arguments JSON" rows="10" spellcheck="false" bind:value={source}></textarea>
  {:else}
    {#each fields as field}
      {@const { name, spec, options, text, required } = field}
      {@const value = Object.hasOwn(values, name) ? values[name] : spec.default}
      <label>{name}{required ? ' *' : ''} <small>{spec.type ?? 'JSON'}</small>
        {#if options}
          <select {name} {required} value={json(value) ?? ''}>
            <option value="">Choose…</option>
            {#each options as option}<option value={json(option)}>{json(option)}</option>{/each}
          </select>
        {:else if text}
          <input {name} {required} value={value ?? ''} minlength={spec.minLength} maxlength={spec.maxLength} />
        {:else if ['number', 'integer'].includes(spec.type)}
          <input {name} {required} type="number" value={value ?? ''} min={spec.minimum} max={spec.maximum}
            step={spec.type === 'integer' ? 1 : 'any'} />
        {:else}
          <textarea {name} {required} rows="4" placeholder="JSON" value={json(value) ?? ''}></textarea>
        {/if}
        {#if spec.description}<small>{spec.description}</small>{/if}
      </label>
    {:else}
      <p>No named fields. Use JSON for custom arguments.</p>
    {/each}
  {/if}
  {#if error}<p role="alert">{error}</p>{/if}
  <button class="primary">Call tool</button>
</form>
