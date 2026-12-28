<script>
  import { json, links, media, parse } from './protocol.js'
  let { entry, follow, canRead } = $props()
  const value = $derived(entry.response ?? entry.error)
  const files = $derived(media(value))
  const uris = $derived(links(value))
  let view = $state('Structured')

  function content(item) {
    const block = item?.content ?? item
    const text = block?.resource?.text ?? block?.text
    if (typeof text !== 'string') return json(block)
    try { return json(parse(text)) } catch { return text }
  }
</script>

<article>
  <div class="dot-row">
    <code>{entry.method}</code><small>{new Date(entry.time).toLocaleTimeString()} · {entry.ms} ms</small>
    <strong class:failed={['Error', 'Denied', 'Outcome unknown', 'Truncated'].includes(entry.status)}>{entry.status}</strong>
  </div>
  {#if entry.status === 'Outcome unknown'}<p role="alert">The tool may have run. Verify its effects before issuing another call.</p>{/if}
  {#if entry.error}
    <pre>{entry.error}</pre>
  {:else}
    <div class="dot-shelf">
      {#each ['Structured', 'JSON', 'Media'] as mode}
        <button aria-pressed={mode === view} onclick={() => view = mode}>{mode}{mode === 'Media' ? ` (${files.length})` : ''}</button>
      {/each}
    </div>
    {#if view === 'Media'}
      {#each files as file}
        <figure>
          {#if file.image}<img src={file.src} alt={file.label} />
          {:else}<audio controls preload="none" src={file.src}></audio>{/if}
          <figcaption>{file.label}</figcaption>
        </figure>
      {:else}<p>No supported inline images or audio.</p>{/each}
    {:else if view === 'JSON'}
      <pre>{json(value)}</pre>
    {:else if value?.structuredContent != null}
      <pre>{json(value.structuredContent)}</pre>
    {:else if Array.isArray(value?.contents ?? value?.messages ?? value?.content)}
      {#each value.contents ?? value.messages ?? value.content as item}
        <strong>{item?.role ?? item?.uri ?? item?.type ?? 'Content'}</strong>
        <pre>{content(item)}</pre>
      {/each}
    {:else}
      <pre>{json(value)}</pre>
    {/if}
    {#if uris.length}
      <details open>
        <summary>Resource links · {uris.length}</summary>
        {#each uris as uri}
          <button class="link" disabled={!canRead(uri)} onclick={() => follow(uri)}>Read {uri}</button>
        {/each}
      </details>
    {/if}
  {/if}
  {#if entry.params}<details><summary>Request JSON</summary><pre>{json(entry.params)}</pre></details>{/if}
</article>
