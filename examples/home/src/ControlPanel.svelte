<script>
  import { displayValue } from './controls.js'
  import { Dial } from 'shell:controls'
  let { item, choices, disabled, preview } = $props()
  let levels = $derived(choices.filter(choice => choice.field))
  let draft = $state({})
</script>

{#snippet setting(choice)}
  {@const value = draft[choice.field] ?? choice.value}
  <div class="level">
    <Dial label={choice.label} min={choice.min} max={choice.max} step={choice.step} {value} {disabled}
      format={n => displayValue(choice, n)} onChange={n => { draft[choice.field] = n }} />
    <small>Current: {Number.isFinite(choice.current) ? displayValue(choice, choice.current) : 'No level reported'} · Preview only</small>
  </div>
  <div class="actions">
    <button class="primary" {disabled} onclick={() => preview(item, { ...choice, value })}>Review {displayValue(choice, value)}</button>
  </div>
{/snippet}

<div class="actions">
  {#each choices.filter(choice => !choice.field) as choice}
    <button disabled={disabled || choice.expected === item.state} onclick={() => preview(item, choice)}>{choice.label}</button>
  {/each}
</div>
{#each levels as choice (choice.field)}
  {@render setting(choice)}
{/each}
{#if item.domain === 'lock'}
  <p>Lock status only. Use Home Assistant for lock controls.</p>
{:else if item.domain === 'climate' && !levels.length && choices.length}
  <p>Temperature control requires a known unit and permission.</p>
{:else if !choices.length}
  <p>Read only · No control available.</p>
{/if}
