<script lang="ts">
  import type { Numeric } from './controls'
  import { duration } from './clock'
  import Dial from './Dial.svelte'
  let props: Numeric = $props()
</script>

<Dial max={3600} step={60} format={duration} {...props} />
