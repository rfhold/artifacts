<script>
  import { onMount } from 'svelte'
  import { mount } from './app.js'
  import './style.css'

  let root
  onMount(() => mount(root))
</script>

<main bind:this={root} class="dots"></main>
