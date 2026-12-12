<script lang="ts">
  import { untrack } from 'svelte'
  import { Download, Save, Upload } from '@lucide/svelte'
  import { Button, FileEditor, TextField } from '../ui'
  import type { Item } from './storage'
  import { download as fetchFile } from '../persistence'

  let { items, item, save, remove, busy, saveLabel = 'Save', dirty = $bindable() }: {
    items: Item[]
    saveLabel?: string
    item?: Item
    save: (item: Item) => void
    remove: () => void
    busy: boolean
    dirty: boolean
  } = $props()
  const initial = untrack(() => item)
  let path = $state(initial?.path ?? '')
  let text = $state('')
  let binary = $state.raw<Blob>()
  let mime = $state('text/plain')
  let error = $state('')
  let reading = $state(false)
  let fileInput: HTMLInputElement = $state()!

  let failed = $state(false)
  async function read(data: Item['data']) {
    if (typeof data === 'string') {
      text = data
      return
    }
    reading = true
    failed = false
    error = ''
    try {
      if (!(data instanceof Blob)) data = await fetchFile(data)
      const bytes = await data.arrayBuffer()
      mime = data.type || 'application/octet-stream'
      try {
        const decoded = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes)
        binary = decoded.includes('\0') ? data : undefined
        text = decoded
      } catch {
        binary = data
      }
    } catch {
      failed = true
      error = 'Could not read the file.'
    } finally {
      reading = false
    }
  }
  if (initial) void read(initial.data)

  function content() {
    return binary ?? new Blob([text], { type: mime })
  }

  function download() {
    const link = document.createElement('a')
    link.href = URL.createObjectURL(content())
    link.download = path.split('/').at(-1) || 'download'
    link.click()
    setTimeout(() => URL.revokeObjectURL(link.href), 1000)
  }

  function submit(event: SubmitEvent) {
    event.preventDefault()
    const key = path.trim()
    const parts = key.split('/')
    if (parts.some(p => !p.trim() || p === '.' || p === '..')) {
      error = 'Enter a relative path without empty, . or .. segments.'
      return
    }
    if (key !== item?.path && items.some(i => i.path === key)) {
      error = 'This path already exists.'
      return
    }
    error = ''
    save({ path: key, data: content() })
  }
</script>

<form onsubmit={submit} oninput={() => { dirty = true; error = '' }}>
  <div class="bar">
    <h2>{item ? 'Edit' : 'New'} file</h2>
    {#if dirty}<small>Unsaved</small>{/if}
      <input hidden type="file" bind:this={fileInput} onchange={() => {
        const file = fileInput.files?.[0]
        if (!file) return
        if (!path) path = file.name
        dirty = true
        void read(file)
        fileInput.value = ''
      }} />
      <Button label={item ? 'Replace' : 'Upload'} icon={Upload} variant="secondary"
        disabled={reading || busy} onclick={() => fileInput.click()} />
      {#if item || binary || text}
        <Button label="Download" icon={Download} variant="secondary" onclick={download} disabled={reading || failed} />
      {/if}
  </div>
  <TextField label="File path" placeholder="images/cover.png" bind:value={path} required />
  {#if reading}
    <p>Reading file…</p>
  {:else if failed}
    <p>Reopen the file to retry or replace it.</p>
  {:else if binary}
    <p>{mime} · {binary.size.toLocaleString()} bytes · Binary file</p>
  {:else}
    <FileEditor {path}
      bind:value={text} onchange={() => { dirty = true; error = '' }} />
  {/if}
  {#if error}<p role="alert">{error}</p>{/if}
  <footer>
    {#if item}
      <Button label="Delete" variant="danger" disabled={busy} onclick={remove} />
    {/if}
    <div>
      <Button label={saveLabel} icon={Save} type="submit" disabled={busy || reading || failed || (!dirty && !!item)} />
    </div>
  </footer>
</form>

<style>
  .bar { display: flex; align-items: center; gap: 10px; flex-wrap: wrap }
  .bar h2 { margin-right: auto }
  small { color: var(--accent) }
  [role="alert"] { color: var(--danger) }
</style>
