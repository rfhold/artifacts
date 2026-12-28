<script>
  import 'shell:dot'
  let count = $state(0)
</script>

<main data-dot class="dot-panel">
  <h1>Hello, Svelte</h1>
  <button onclick={() => count++}>Count: {count}</button>
</main>
