<script>
  import { dataOf, partial, time, title } from './status.js'
  let { value, subject } = $props()
  let state = $derived(value?.state ?? (dataOf(value) == null ? 'unavailable' : 'observed'))
  let stamp = $derived(value?.observed_at ?? value?.sampled_at)
</script>

<p class="ce-fresh" data-state={state}>
  <strong>{subject}:</strong> {title(state)}{partial(value) && state !== 'partial' ? ' · Partial coverage' : ''}
  {#if stamp} · {time(stamp)}{/if}
</p>
