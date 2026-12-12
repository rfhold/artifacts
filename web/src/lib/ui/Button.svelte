<script lang="ts">
  import type { HTMLButtonAttributes } from 'svelte/elements'
  import type { Component } from 'svelte'

  let { label, icon: Glyph, variant = 'primary', type = 'button', ...props }:
    Omit<HTMLButtonAttributes, 'children'> & {
      label: string
      icon?: Component<{ size: number; 'aria-hidden': 'true' }>
      variant?: 'primary' | 'secondary' | 'danger'
    } = $props()
</script>

<button {type} data-variant={variant} {...props}>
  {#if Glyph}<Glyph size={16} aria-hidden="true" />{/if}
  {label}
</button>

<style>
  button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 7px;
    padding: 8px 14px;
    color: var(--on-accent);
    background: var(--accent);
    border: 1px solid transparent;
    border-radius: var(--radius);
    font-weight: 550;
    white-space: nowrap;
    cursor: pointer;
  }
  button:not([data-variant="primary"]) {
    background: var(--surface);
    border-color: var(--border);
    color: var(--ink);
  }
  button[data-variant="danger"] { color: var(--danger) }
  button:hover:enabled { filter: brightness(.94) }
  button:disabled { opacity: .55; cursor: not-allowed }
</style>
