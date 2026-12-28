<script lang="ts">
  import type { HTMLInputAttributes } from 'svelte/elements'

  const id = $props.id()
  let { label, hint, error, value = $bindable(''), ...props }:
    Omit<HTMLInputAttributes, 'value' | 'type'> & {
      label: string
      hint?: string
      error?: string
      value?: string
    } = $props()
</script>

<label>
  {label}
  <input {...props} bind:value aria-invalid={!!error} aria-describedby={hint || error ? id : undefined} />
</label>
{#if hint || error}
  <small {id} class:invalid={!!error}>{error || hint}</small>
{/if}

<style>
  label { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; font-weight: 500 }
  input {
    min-width: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    padding: 9px 12px;
    background: var(--plate);
    font-weight: 400;
  }
  small { display: block; color: var(--muted); margin-top: 5px; font-size: 13px }
  input[aria-invalid="true"] { border-color: var(--danger) }
  .invalid { color: var(--danger) }
</style>
