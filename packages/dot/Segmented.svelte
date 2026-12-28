<script lang="ts">
  import type { Control } from './controls'
  let { label, options, value, disabled, pending, onChange }: Control<string> & {
    options: { value: string; label: string; disabled?: boolean }[]
  } = $props()
</script>

<div class="dot-row" role="group" aria-label={label} aria-busy={!!pending}>
  {#each options as item (item.value)}
    <button type="button" aria-pressed={item.value === value} disabled={disabled || pending || item.disabled}
      onclick={() => { if (value !== item.value) onChange(item.value) }}>
      {item.label}
    </button>
  {/each}
  {#if pending}<span role="status">Pending</span>{/if}
</div>
