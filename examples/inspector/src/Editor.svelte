<script>
  import { args, json } from './protocol.js'
  import { branches, fields, fromForm, readPath, redact, validate } from './schema.js'

  let { schema, submit, label, save, template, children, disabled = false } = $props()
  const actions = $derived(branches(schema))
  let values = $state.raw({})
  let action = $derived(values.action)
  const descriptors = $derived(fields(schema, action))
  let raw = $state(false)
  let source = $state('{}')
  let form = $state()
  let error = $state('')

  function read() {
    return raw ? args(source) : fromForm(new FormData(form), descriptors, values)
  }

  function edit(task) {
    error = ''
    try { task() } catch (e) { error = e.message }
  }

  function toggle() {
    const next = read()
    if (raw) {
      if (actions.length && !actions.some(option => option.name === next.action)) throw Error('Choose an advertised action in JSON.')
      const named = fields(schema, next.action)
      if (!named.length && !actions.length && Object.keys(next).length) throw Error('This schema has no form fields. Continue editing JSON.')
      for (const { keys, spec } of named) {
        const value = readPath(next, keys)
        if (value !== undefined && spec.type === 'string' && typeof value !== 'string') throw Error('Use JSON to preserve non-string values.')
      }
      values = next
    } else source = json(next)
    raw = !raw
  }
</script>

<form bind:this={form} onsubmit={event => { event.preventDefault(); edit(() => submit(validate(schema, read()))) }}>
  <div class="dot-row">
    <strong>{raw ? 'JSON' : 'Arguments'}</strong>
    <button type="button" onclick={() => edit(toggle)}>{raw ? 'Use form' : 'Edit JSON'}</button>
    {#if save}
      <button type="button" onclick={() => edit(() => save(redact(schema, read())))}>Save redacted template</button>
      {#if template}
        <button type="button" onclick={() => edit(() => { source = json(template); raw = true })}>Load template</button>
      {/if}
    {/if}
  </div>
  {#if template}<small>Saved for this session. Replace blank values before sending.</small>{/if}
  {#if raw}
    <textarea aria-label="Arguments JSON" rows="9" spellcheck="false" bind:value={source}></textarea>
  {:else}
    {#if actions.length}
      <label>Action
        <select required value={action ?? ''} onchange={event => { values = { action: event.currentTarget.value }; error = '' }}>
          <option value="">Choose action…</option>
          {#each actions as option}<option value={option.name}>{option.name}</option>{/each}
        </select>
      </label>
    {/if}
    {#key values}
      {#if !actions.length || action}
        <div class="fields">
          {#each descriptors as field, i}
            {@const { name, keys, spec, required, options } = field}
            {@const initial = readPath(values, keys)}
            {@const value = initial === undefined && !Object.keys(values).length ? spec.default ?? spec.const : initial}
            <label>
              <span>{name}{required ? ' *' : ''} <small>{spec.type ?? 'JSON'}</small></span>
              {#if options}
                <select name={i} {required} value={json(value) ?? ''}>
                  <option value="">Choose…</option>
                  {#each options as option}<option value={json(option)}>{json(option)}</option>{/each}
                </select>
              {:else if spec.type === 'string'}
                <input name={i} {required} value={value ?? ''} minlength={spec.minLength} maxlength={spec.maxLength} />
              {:else if ['number', 'integer'].includes(spec.type)}
                <input name={i} {required} type="number" value={value ?? ''} min={spec.minimum} max={spec.maximum}
                  step={spec.type === 'integer' ? 1 : 'any'} />
              {:else}
                <textarea name={i} {required} rows="3" placeholder="JSON" value={json(value) ?? ''}></textarea>
              {/if}
              {#if spec.description}<small>{spec.description}</small>{/if}
            </label>
          {:else}
            <small>No named fields. Use JSON for custom arguments.</small>
          {/each}
        </div>
      {/if}
    {/key}
  {/if}
  {@render children?.()}
  {#if error}<p role="alert">{error}</p>{/if}
  <div><button {disabled} class="primary">{label}</button></div>
</form>
