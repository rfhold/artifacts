<script lang="ts">
  import type { Numeric } from './controls'
  import Range from './Range.svelte'
  let props: Numeric = $props()
</script>

<Range {...props} dial />
