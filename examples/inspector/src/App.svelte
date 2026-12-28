<script>
  import { onMount } from 'svelte'
  import { mcp } from 'shell:bridge'
  import 'shell:dot'
  import { createFeedback } from 'artifact:feedback'
  import Workspace from './Workspace.svelte'
  import './style.css'

  const feedback = createFeedback()
  let servers = $state([])
  let alias = $state('')
  let error = $state('')
  let unknown = $state.raw([])

  onMount(() => {
    mcp.ready().then(() => {
      servers = mcp.servers().filter(name => !name.startsWith('dep.feedback.'))
      alias = servers[0] ?? ''
      if (!alias) error = 'Add a server binding to this artifact in Configuration.'
    }).catch(e => error = String(e))
    return () => feedback.destroy()
  })
</script>

<div data-dot data-feedback-private class="inspector">
  <header class="dot-row">
    <h1>MCP Inspector</h1>
    <div class="leader"></div>
    <label>Server
      <select bind:value={alias} disabled={!servers.length}>
        {#each servers as server}<option value={server}>{server}</option>{/each}
      </select>
    </label>
    <button onclick={() => feedback.open()}>Feedback</button>
  </header>
  <main>
    {#each unknown as notice (notice)}
      <div class="dot-row">
        <p role="alert">{notice.text} · Outcome unknown. Check for changes before calling again.</p>
        <button onclick={() => unknown = unknown.filter(item => item !== notice)}>Dismiss</button>
      </div>
    {/each}
    {#if alias}
      {#key alias}
        <Workspace {alias} warn={text => unknown = [{ text }, ...unknown]} />
      {/key}
    {:else}
      <p role="status">{error || 'Waiting for the host…'}</p>
    {/if}
  </main>
</div>
