<script>
  import { onDestroy } from 'svelte'
  import { camera, clock } from './home.js'
  let { items, server } = $props()
  let frames = $state({})
  let active = $state('')
  let dialog = $state()
  const requests = new Map()
  const clear = id => {
    requests.get(id)?.abort()
    requests.delete(id)
    delete frames[id]
  }
  onDestroy(() => { for (const request of requests.values()) request.abort() })
  $effect(() => {
    for (const id of Object.keys(frames)) if (!items.some(item => item.id === id)) clear(id)
    if (!frames[active]?.src) dialog?.close()
  })
  async function capture(item) {
    const id = item.id
    if (!frames[id] && Object.keys(frames).length >= 4) return
    clear(id)
    const request = new AbortController()
    requests.set(id, request)
    frames[id] = { pending: true }
    try {
      const src = await camera(server, item, request.signal)
      if (!request.signal.aborted) frames[id] = { src, at: Date.now(), name: item.name }
    } catch {
      if (!request.signal.aborted) frames[id] = { error: true }
    }
  }
</script>

<section>
  <h2>Snapshots</h2>
  <p>Choose up to four cameras. Images clear when you leave this view.</p>
  <div class="tiles">
    {#each items as item (item.id)}
      {@const frame = frames[item.id]}
      <article class="panel">
        <h3>{item.name}</h3>
        {#if frame?.src}
          <button class="image" onclick={() => { active = item.id; dialog.showModal() }}>
            <img src={frame.src} alt={`Expand snapshot from ${item.name}`} />
          </button>
          <small>Received {clock(frame.at)} · Capture time unknown</small>
        {:else if frame?.error}<p role="alert">Snapshot unavailable. Check camera access.</p>{/if}
        <div class="actions">
          <button disabled={frame?.pending || (!frame && Object.keys(frames).length >= 4)}
            onclick={() => capture(item)}>{frame?.pending ? 'Request in progress…' : frame ? 'Refresh' : 'View snapshot'}</button>
          {#if frame}<button onclick={() => clear(item.id)}>Clear</button>{/if}
        </div>
      </article>
    {:else}<p>No cameras available.</p>{/each}
  </div>
  <dialog class="fullscreen" bind:this={dialog} onclose={() => { active = '' }} aria-label="Camera snapshot">
    <button onclick={() => dialog.close()}>Close</button>
    {#if frames[active]?.src}<img src={frames[active].src} alt={`Snapshot from ${frames[active].name}`} />{/if}
  </dialog>
</section>
