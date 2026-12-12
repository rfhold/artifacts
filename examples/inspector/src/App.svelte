<script>
  import { onMount } from 'svelte'
  import { mcp } from 'shell:bridge'
  import Workspace from './Workspace.svelte'
  import './style.css'

  let servers = $state([])
  let alias = $state('')
  let error = $state('')
  let history = $state.raw([])

  onMount(() => {
    mcp.ready().then(() => {
      servers = mcp.servers()
      alias = servers[0] ?? ''
      if (!alias) error = 'Add a server binding to this artifact in Configuration.'
    }).catch(e => error = String(e))
  })

  function record(entry) {
    history = [{ time: new Date().toLocaleTimeString(), ...entry }, ...history.slice(0, 99)]
  }
</script>

<header>
  <div class="wrap row">
    <h1><span>MCP</span> Inspector</h1>
    <label>Server
      <select bind:value={alias} disabled={!servers.length}>
        {#each servers as server}<option>{server}</option>{/each}
      </select>
    </label>
  </div>
</header>
<main class="wrap">
  {#if alias}
    {#key alias}
      <Workspace {alias} {history} {record} clear={() => history = []} />
    {/key}
  {:else}
    <p role="status">{error || 'Waiting for the host…'}</p>
  {/if}
</main>
