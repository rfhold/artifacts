<script>
  import { onMount } from 'svelte'
  import { canComplete, changeTask, taskList, taskLists, validSummary } from './tasks.js'
  import { clock } from './home.js'

  let { server, tools, guard = $bindable() } = $props()
  let lists = $state.raw([])
  let id = $state('')
  let target = $derived(lists.find(entry => entry.entity_id === id))
  let list = $state.raw(null)
  let pending = $derived(list?.items.filter(item => item.status === 'needs_action') ?? [])
  let done = $derived(list?.items.filter(item => item.status === 'completed') ?? [])
  let add = $derived(list?.canAdd && tools.includes('todo_add_item'))
  let complete = $derived(list?.canComplete && tools.includes('todo_complete_item'))
  let draft = $state('')
  let busy = $state(false)
  let writing = $state(false)
  let status = $state('')
  let error = $state(false)
  let checked = $state(0)
  let request

  export async function refresh(next = id) {
    if (busy || document.hidden) return
    const controller = request = new AbortController()
    busy = true
    error = false
    if (next !== id) {
      draft = status = ''
      list = null
    }
    try {
      const entries = await taskLists(server, controller.signal)
      if (controller.signal.aborted) return
      lists = entries
      id = guard?.id || next || entries.find(entry => entry.available)?.entity_id || entries[0]?.entity_id || ''
      const value = target?.available ? await taskList(server, target, controller.signal).catch(() => null) : null
      if (controller.signal.aborted) return
      list = value
      error = Boolean(target?.available && !list)
      checked = Date.now()
      if (!target && id) {
        draft = ''
        if (!guard) id = ''
      }
    } catch {
      if (controller.signal.aborted) return
      list = null
      lists = []
      error = true
    } finally {
      if (!controller.signal.aborted) busy = false
    }
  }

  async function submit(change) {
    if (busy || guard || !list || document.hidden) return
    busy = writing = true
    status = ''
    const controller = request = new AbortController()
    const result = await changeTask(server, list, tools, change, controller.signal, () => {
      guard = { id, status: 'unknown', add: change.summary !== undefined }
    })
    if (controller.signal.aborted) return
    list = result.list
    checked = Date.now()
    error = !list
    status = result.status
    guard = ['unknown', 'pending'].includes(status) ? { ...guard, status } : null
    if (status === 'observed' && change.summary) draft = ''
    busy = writing = false
  }

  onMount(() => {
    refresh()
    const timer = setInterval(refresh, 30000)
    return () => { clearInterval(timer); request?.abort() }
  })
</script>

<section class="panel tasks" aria-label="Home Assistant tasks">
  <div class="heading">
    <h2>Tasks</h2>
    <button disabled={busy} onclick={() => refresh()}>Refresh lists</button>
  </div>
  <small>Home Assistant · Separate from Artifacts Todo</small>
  {#if lists.length}
    <label>List
      <select value={id} disabled={busy || !!guard} onchange={event => refresh(event.currentTarget.value)}>
        {#if !target}<option value={id}>List unavailable</option>{/if}
        {#each lists as entry}
          <option value={entry.entity_id}>{entry.name} · {entry.entity_id}{entry.available ? '' : ' · Unavailable'}</option>
        {/each}
      </select>
    </label>
  {/if}
  {#if writing}
    <p role="status">Checking the list and your request…</p>
  {:else if guard}
    <div class="notice" role="alert">
      {guard.status === 'pending' ? 'Home Assistant accepted the request. The change is still unverified.' : 'Task update outcome unknown.'}
      Check the list before making another change.
      <button disabled={busy || !list || list.target.entity_id !== guard.id}
        onclick={() => { if (guard.add) draft = ''; guard = null; status = '' }}>I checked the list</button>
    </div>
  {:else if status === 'changed'}
    <p role="alert">The list or your access changed. Review the latest list before making a new request.</p>
  {:else if status === 'observed'}
    <p role="status">The refreshed list shows your change.</p>
  {/if}
  {#if busy && !writing}<small role="status">Checking lists…</small>{/if}
  {#if error}
    <p role="alert">Tasks unavailable. Check your connection and list access.</p>
  {:else if list}
    <small>{pending.length} open · Checked {clock(checked)}{!add && !complete ? ' · Read only' : ''}</small>
    {#if add}
      <form class="actions" onsubmit={event => { event.preventDefault(); submit({ summary: draft }) }}>
        <input aria-label="New task" autocomplete="off" placeholder="New task" bind:value={draft} disabled={writing || !!guard} />
        <button type="submit" class="primary" disabled={busy || !!guard || !validSummary(draft)}>Add task</button>
      </form>
      {#if draft && !validSummary(draft)}<small>Enter one line of text, up to 256 UTF-8 bytes.</small>{/if}
    {:else if list.items.length >= 256}
      <small>This list has reached the 256-item limit.</small>
    {/if}
    {#each pending as item (item.uid)}
      <div class="row">
        <bdi>{item.summary}</bdi>
        {#if complete}
          {#if canComplete(list, item.uid)}
            <button disabled={busy || !!guard} onclick={() => submit({ uid: item.uid })}>Complete</button>
          {:else}
            <small>Ambiguous item ID. Check Home Assistant.</small>
          {/if}
        {/if}
      </div>
    {:else}<p>No open tasks.</p>{/each}
    {#if done.length}
      <details>
        <summary>Completed · {done.length}</summary>
        {#each done as item}<p><bdi>{item.summary}</bdi></p>{/each}
      </details>
    {/if}
  {:else if !busy}
    <p>{lists.length || guard ? 'This list is unavailable.' : 'No Home Assistant lists available.'}</p>
  {/if}
</section>
