<script lang="ts">
  import type { Control } from './controls'
  let { label, value, disabled, pending, onChange }: Control<boolean> = $props()
</script>

<button type="button" role="switch" aria-label={label} aria-checked={value} aria-busy={!!pending}
  disabled={disabled || pending} onclick={() => onChange(!value)}>
  {label} · {pending ? 'Pending' : value ? 'On' : 'Off'}
</button>
