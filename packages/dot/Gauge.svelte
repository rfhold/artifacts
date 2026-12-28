<script lang="ts">
  let { label, value, min = 0, max = 100, format = String }: {
    label: string; value: number | null; min?: number; max?: number; format?: (n: number) => string
  } = $props()
</script>

<div class="dot-row">
  {label}:
  {#if value != null && Number.isFinite(value)}
    <meter aria-label={label} {min} {max} {value} aria-valuetext={format(value)}></meter>
    <output>{format(value)}</output>
  {:else}
    Unavailable
  {/if}
</div>
