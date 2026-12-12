<script lang="ts">
  import { File, Folder, Table2, Braces } from '@lucide/svelte'
  import type { Item } from './storage'

  let { items, objects, selected, select }: {
    items: Item[]
    objects: boolean
    selected?: string
    select: (item: Item) => void
  } = $props()

  type Branch = { folders: Map<string, Branch>; leaves: Item[] }
  function branch(): Branch {
    return { folders: new Map(), leaves: [] }
  }
  let root = $derived.by(() => {
    const tree = branch()
    for (const item of items.toSorted((a, b) => a.path.localeCompare(b.path))) {
      let node = tree
      for (const part of item.path.split('/').slice(0, -1)) {
        if (!node.folders.has(part)) node.folders.set(part, branch())
        node = node.folders.get(part)!
      }
      node.leaves.push(item)
    }
    return tree
  })
</script>

{#snippet children(node: Branch)}
  {#each node.folders as [name, folder] (name)}
    <details open>
      <summary>
        {#if objects}<Folder size={16} />{:else}<Table2 size={16} />{/if}
        {name}
      </summary>
      <div>{@render children(folder)}</div>
    </details>
  {/each}
  {#each node.leaves as item (item.path)}
    <button title={item.path} aria-current={item.path === selected} onclick={() => select(item)}>
      {#if objects}<File size={15} />{:else}<Braces size={15} />{/if}
      {item.path.split('/').at(-1)}
    </button>
  {/each}
{/snippet}

{@render children(root)}

<style>
  div { margin-left: 13px; padding-left: 6px; border-left: 1px solid var(--border) }
  button, summary {
    cursor: pointer;
    padding: 7px;
    overflow-wrap: anywhere;
    border-radius: 6px;
  }
  summary { font-weight: 550 }
  summary::marker { color: var(--muted) }
  summary :global(svg) { vertical-align: -3px; margin-right: 4px; color: var(--accent) }
  button {
    display: flex;
    gap: 7px;
    align-items: center;
    text-align: left;
    width: 100%;
    background: none;
    border: none;
    color: var(--muted);
  }
  button :global(svg) { flex-shrink: 0 }
  button:hover, summary:hover { background: var(--canvas); color: var(--ink) }
  button[aria-current="true"] { background: var(--tint); color: var(--accent) }
</style>
