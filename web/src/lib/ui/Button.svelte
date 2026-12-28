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
    padding: 7px 14px;
    color: var(--on-accent);
    background: var(--accent);
    border: 1px solid transparent;
    border-radius: var(--radius);
    font-size: .933em;
    font-weight: 500;
    overflow-wrap: anywhere;
    cursor: pointer;
  }
  button:not([data-variant="primary"]) {
    background: var(--plate);
    border-color: var(--line);
    color: var(--ink);
  }
  button[data-variant="danger"] { color: var(--danger) }
  button:hover:enabled { background: var(--tint) }
  button[data-variant="primary"]:hover:enabled { background: white }
  button[data-variant="primary"]:active:enabled { background: #d9d5cc }
  button[data-variant]:disabled { background: var(--surface); color: var(--muted); border-color: var(--border); cursor: not-allowed }
</style>
