<script>
  import { onMount } from 'svelte'
  import { SvelteMap, SvelteSet } from 'svelte/reactivity'
  import { mcp } from 'shell:bridge'
  import { navigation } from 'shell:navigation'
  import { config } from 'shell:config'
  import { FileEditor } from 'shell:editor'
  import { createFeedback } from 'artifact:feedback'
  import { createComments } from 'artifact:comments'
  import { encode, imageType, preview, resolve, route, tree, valid } from './files.js'
  import './docs.css'

  const { title = 'Docs', storeId, editable = true } = config
  const feedback = createFeedback({ binding: 'feedback' })
  const comments = createComments({ binding: 'comments' })
  const root = String(config.root ?? '').replace(/^\/+|\/+$/g, '')
  const prefix = root ? root + '/' : ''
  const home = String(config.home || 'README.md').replace(/^\/+/, '')
  const abort = new AbortController()
  const { signal } = abort
  const drafts = new SvelteMap()
  const collapsed = new SvelteSet()
  let location = $state(navigation.current())
  let target = $derived(resolve(home, location, home))
  let path = $derived(target?.path ?? '')
  let parts = $derived(path.split('/'))
  let commentScope = $state('document')
  let query = $state('')
  let mobile = $state(false)
  let files = $state.raw(new Map())
  let paths = $derived([...new Set([...files.keys(), ...drafts.keys()])].sort((a, b) => a.localeCompare(b)))
  let listing = $derived(tree(paths, query))
  let revision = $derived(files.get(path)?.revision)
  let draft = $derived(drafts.get(path))
  let conflict = $derived(draft && draft.revision !== revision)
  let dirty = $derived([...drafts.values()].some(d => d.original !== d.text))
  $effect(() => navigation.setDirty(dirty))
  let loaded = $state.raw()
  let ready = $state(false)
  let live = $state(false)
  let syncing = $state(false)
  let busy = $state(false)
  let error = $state('')
  let syncError = $state('')
  let retry = $state(0)
  let dialog, article, search
  let upload = $state()
  let action = $state('')
  let actionRevision
  let destination = $state('')
  let attachment = $state.raw()
  let dialogError = $state('')
  let generation = 0

  const key = path => ({ storeId, key: prefix + path })

  function openComments() {
    const directory = path.slice(0, path.lastIndexOf('/') + 1)
    if (commentScope === 'document') comments.openPanel({ resourceId: path })
    else if (commentScope === 'directory') comments.openPanel({ pathPrefix: route(directory) })
    else comments.openPanel()
  }

  function discuss(node, name) {
    const markdown = node.querySelector('.markdown')
    if (!markdown) return
    let attachment
    function attach() {
      if (!markdown.childElementCount) return
      observer.disconnect()
      const counts = new Map()
      let section = ''
      for (const block of markdown.querySelectorAll(':scope > :is(h1,h2,h3,h4,h5,h6,p,pre,blockquote,table), :scope > :is(ul,ol) > li')) {
        if (block.id) {
          section = block.id
          block.dataset.commentId = `heading:${section}`
          continue
        }
        const text = block.textContent.trim().replace(/\s+/g, ' ') || block.querySelector('img')?.dataset.source || ''
        let hash = 2166136261
        for (let i = 0; i < text.length; i++) hash = Math.imul(hash ^ text.charCodeAt(i), 16777619)
        const id = `${section}:${block.localName}:${hash >>> 0}`
        const count = counts.get(id) ?? 0
        counts.set(id, count + 1)
        block.dataset.commentId = `${id}:${count}`
      }
      attachment = comments.attach(markdown, { resource: { id: name, title: name, path: route(name) } })
    }
    const observer = new MutationObserver(attach)
    observer.observe(markdown, { childList: true })
    attach()
    return { destroy() { observer.disconnect(); attachment?.destroy() } }
  }

  async function call(name, args) {
    const result = await mcp.server('artifacts').callTool({ name, arguments: args }, { signal })
    if (result.isError) throw Error(result.content?.[0]?.text || `${name} failed`)
    return result.structuredContent
  }

  async function refresh() {
    const id = ++generation
    syncing = true
    try {
      if (!storeId || (root && !valid(root)) || !valid(home)) throw Error('Check storeId, root and home in the Docs configuration.')
      const next = new Map()
      let cursor = ''
      do {
        const page = await call('list_objects', { storeId, prefix, cursor })
        if (id !== generation) return
        for (const object of page.objects) {
          const name = object.key.key.slice(prefix.length)
          if (object.key.key.startsWith(prefix) && valid(name)) next.set(name, object)
        }
        cursor = page.nextCursor
      } while (cursor)
      files = next
      ready = true
      syncError = ''
    } catch (e) {
      if (id === generation && !signal.aborted) syncError = String(e)
    } finally {
      if (id === generation) syncing = false
    }
  }

  async function connect() {
    try {
      await mcp.ready()
      if (signal.aborted) return
      await refresh()
      if (!storeId) return
      const notifications = { resourceSubscriptions: [`artifacts://stores/${storeId}/objects`] }
      for await (const message of mcp.server('artifacts').listen({ notifications }, { signal })) {
        live = true
        await refresh()
      }
    } catch (e) {
      if (!ready && !signal.aborted) syncError = String(e)
    } finally {
      live = false
    }
  }

  function select(next) {
    if (location !== next) {
      if (draft && draft.text === draft.original) drafts.delete(path)
      dialog.close()
      error = ''
      location = next
    }
    mobile = false
    for (let i = 1; i < parts.length; i++) collapsed.delete(parts.slice(0, i).join('/') + '/')
  }

  function go(next) {
    select(next)
    navigation.push(next)
  }

  function link(href) {
    const dest = resolve(path, href, home)
    if (!dest) {
      error = 'This link points outside the documentation.'
      return
    }
    const name = [dest.path, dest.path + '.md', dest.path + '/README.md'].find(p => files.has(p)) ?? dest.path
    go(route(name) + dest.fragment)
  }

  onMount(() => {
    const unsubscribe = navigation.subscribe(select)
    connect()
    const timer = setInterval(() => {
      if (!document.hidden && !syncing && !live) refresh()
    }, 15000)
    return () => {
      abort.abort()
      clearInterval(timer)
      unsubscribe()
      comments.destroy()
      feedback.destroy()
    }
  })

  $effect(() => {
    document.title = `${parts.at(-1)} · ${title}`
    const name = path
    const rev = revision
    const editing = !!draft
    void retry
    loaded = undefined
    if (!rev || editing) return
    let active = true
    call('read_object', { key: key(name), revision: rev }).then(({ object, data }) => {
      if (active) loaded = { ...preview(name, object, data), ...object }
    }).catch(e => {
      if (active) loaded = { error: String(e) }
    })
    return () => active = false
  })

  $effect(() => {
    const hash = target?.fragment
    if (!loaded || hash?.startsWith('#comment=')) return
    article.scrollTop = 0
    if (!hash) return
    let id
    try { id = decodeURIComponent(hash.slice(1)) } catch { return }
    const observer = new MutationObserver(scroll)
    function scroll() {
      const heading = article.querySelector(`#${CSS.escape(id)}`)
      if (heading) {
        heading.scrollIntoView()
        observer.disconnect()
      }
    }
    if (id) {
      observer.observe(article, { childList: true, subtree: true })
      scroll()
    }
    return () => observer.disconnect()
  })

  let images = $state.raw(new Map())
  const pending = new Set()
  let resolveImage = $derived.by(() => {
    const current = path
    const index = files
    const urls = images
    return src => {
      const name = resolve(current, src, home)?.path
      const file = index.get(name)
      const type = file && imageType(name, file.contentType)
      if (!type) return ''
      const id = file.revision
      if (!urls.has(id) && !pending.has(id)) {
        pending.add(id)
        call('read_object', { key: key(name), revision: id })
          .then(({ data }) => `data:${type};base64,${data}`)
          .catch(() => '')
          .then(url => {
            pending.delete(id)
            if (files.get(name)?.revision === id) images = new Map(images).set(id, url)
          })
      }
      return urls.get(id) ?? ''
    }
  })

  function edit() {
    drafts.set(path, { ...loaded, original: loaded.text })
  }

  function ask(label, file) {
    action = label
    actionRevision = loaded?.revision
    attachment = file
    const folder = path.slice(0, path.lastIndexOf('/') + 1)
    destination = file ? folder + file.name : label === 'New file' ? (revision ? folder : path) : path
    dialogError = ''
    mobile = false
    dialog.showModal()
  }

  async function run(label) {
    if (busy || !editable) return
    const name = path
    const value = draft
    const dest = destination.trim()
    const source = { key: key(name), expectedRevision: value?.revision ?? actionRevision }
    busy = true
    dialogError = error = ''
    try {
      if (label === 'Discard') {
        drafts.delete(name)
      } else if (label === 'Delete') {
        await call('delete_object', source)
        if (path === name) go('/')
      } else if (label === 'Save') {
        await call('put_object', { ...source, contentType: value.contentType, data: encode(new TextEncoder().encode(value.text)) })
        drafts.delete(name)
      } else {
        if (!valid(dest)) throw Error('Enter a relative file path without empty, . or .. segments.')
        if (files.has(dest) || drafts.has(dest)) throw Error('That path is already in use.')
        if (label === 'Rename') {
          await call('move_object', { ...source, destination: prefix + dest })
        } else {
          const bytes = attachment ? new Uint8Array(await attachment.arrayBuffer())
            : new TextEncoder().encode(label === 'Save copy' ? value.text : '')
          const contentType = attachment?.type || (label === 'Save copy' && value.contentType)
            || (/\.md$/i.test(dest) ? 'text/markdown' : attachment ? 'application/octet-stream' : 'text/plain')
          const { object } = await call('put_object', { key: key(dest), contentType, data: encode(bytes) })
          if (label === 'New file') drafts.set(dest, { ...object, original: '', text: '' })
          if (label === 'Save copy') drafts.delete(name)
        }
        if (path === name) {
          query = ''
          go(route(dest))
        }
      }
      dialog.close()
    } catch (e) {
      if (dialog.open) dialogError = String(e)
      else error = String(e)
    } finally {
      await refresh()
      busy = false
    }
  }

  function shortcuts(event) {
    if (dialog.open) return
    if (event.key === 'Escape') mobile = false
    if (!(event.ctrlKey || event.metaKey)) return
    if (event.key === 's' && draft) {
      event.preventDefault()
      if (!conflict) run('Save')
    } else if (event.key === 'k') {
      event.preventDefault()
      mobile = true
      requestAnimationFrame(() => search.focus())
    }
  }
</script>

<svelte:window onkeydown={shortcuts} onbeforeunload={event => {
  if (dirty) {
    event.preventDefault()
    event.returnValue = true
  }
}} />

{#snippet branch(node)}
  {#each node.folders as [name, child] (child.prefix)}
    {@const expanded = !!query || !collapsed.has(child.prefix)}
    <button class="folder" aria-expanded={expanded} onclick={() => {
      if (expanded) collapsed.add(child.prefix)
      else collapsed.delete(child.prefix)
    }}>
      <svg width="14" height="14" viewBox="0 0 16 16" class:expanded><path d="m6 3 5 5-5 5"/></svg>
      {name}
    </button>
    {#if expanded}<div class="nested">{@render branch(child)}</div>{/if}
  {/each}
  {#each node.files as file (file.path)}
    <a href={navigation.href(route(file.path))} aria-current={file.path === path ? 'page' : undefined}
      onclick={event => {
        if (!event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey) {
          event.preventDefault()
          go(route(file.path))
        }
      }}>
      <svg width="15" height="15" viewBox="0 0 16 16"><path d="M3 1.5h6l4 4v9H3zM9 2v4h4M6 9h4M6 12h3"/></svg>
      <span>{file.name}</span>
      {#if drafts.has(file.path)}<small>Draft</small>{/if}
    </a>
  {/each}
{/snippet}

<div class="docs" class:mobile>
  {#if mobile}<button class="shade" aria-label="Close navigation" onclick={() => mobile = false}></button>{/if}
  <aside>
    <a class="brand" href={navigation.href('/')} onclick={event => { event.preventDefault(); go('/') }}>
      <svg width="29" height="29" viewBox="0 0 24 24"><path d="M3 5q5-2 9 1 4-3 9-1v14q-5-2-9 1-4-3-9-1zM12 6v14"/></svg>
      {title}
    </a>
    <label class="search" data-feedback-private>
      <svg width="17" height="17" viewBox="0 0 20 20"><circle cx="8" cy="8" r="6"/><path d="m13 13 5 5"/></svg>
      <input type="search" placeholder="Search files" aria-label="Search files" bind:this={search} bind:value={query}/>
      {#if !query}<kbd>Ctrl K</kbd>{/if}
    </label>
    <div class="section">Files <span>{paths.length}</span></div>
    <nav aria-label="Files">
      {@render branch(listing)}
      {#if ready && !listing.files.length && !listing.folders.size}
        <p>{query ? 'No matching files' : 'No files yet'}</p>
      {/if}
    </nav>
    {#if editable}
      <div class="actions">
        <button disabled={!ready || busy} onclick={() => ask('New file')}>+ New file</button>
        <button disabled={!ready || busy} onclick={() => upload.click()}>Upload</button>
        <input hidden type="file" bind:this={upload} onchange={() => {
          if (upload.files[0]) ask('Upload', upload.files[0])
          upload.value = ''
        }}/>
      </div>
    {/if}
    <footer><span class:live>{live ? 'Live' : ready ? 'Periodic sync' : 'Connecting'}</span>
      <button disabled={syncing} onclick={() => { retry++; refresh() }}>Refresh</button>
    </footer>
  </aside>
  <main>
    <header>
      <button class="menu" aria-label="Open navigation" onclick={() => mobile = true}>
        <svg width="18" height="18" viewBox="0 0 18 18"><path d="M1 4h16M1 9h16M1 14h16"/></svg>
      </button>
      <div class="crumbs">
        {#each parts as part, i}
          {#if i < parts.length - 1}
            <button onclick={() => { query = parts.slice(0, i + 1).join('/') + '/'; mobile = true }}>{part}</button>
            <span>/</span>
          {:else}<strong>{part}</strong>{/if}
        {/each}
      </div>
      <div class="discussion">
        <button onclick={() => feedback.open()}>Feedback</button>
        <button onclick={openComments}>Comments</button>
        <select aria-label="Comment scope" bind:value={commentScope}>
          <option value="document">This document</option>
          <option value="directory">This directory</option>
          <option value="all">All documents</option>
        </select>
      </div>
      {#if editable && draft}
        <small>{draft.text === draft.original ? 'Editing' : 'Unsaved'}</small>
        <button disabled={busy} onclick={() => draft.text === draft.original ? drafts.delete(path) : ask('Discard')}>Cancel</button>
        <button class="primary" disabled={busy} onclick={() => conflict ? ask('Save copy') : run('Save')}>
          {conflict ? 'Save copy' : 'Save'}
        </button>
      {:else if editable && loaded?.revision}
        <button disabled={busy} onclick={() => ask('Rename')}>Rename</button>
        <button disabled={busy} onclick={() => ask('Delete')}>Delete</button>
        {#if loaded.text !== undefined}<button class="primary" disabled={busy} onclick={edit}>Edit</button>{/if}
      {/if}
    </header>
    {#if syncError || error}<div role="alert">{syncError || error}</div>{/if}
    {#if conflict}
      <div role="alert">This file was {revision ? 'changed' : 'deleted'} elsewhere. Save a copy of your draft or cancel to see the latest version.</div>
    {/if}
    <article bind:this={article}>
      <div class="page">
        {#if draft}
          {#key path}
            <div inert={busy} data-feedback-private>
              <FileEditor {path} label={parts.at(-1)} value={draft.text} readonly={false}
                onchange={text => drafts.set(path, { ...draft, text })} onlink={link} {resolveImage}/>
            </div>
          {/key}
        {:else if !ready || (revision && !loaded)}
          <p>{syncError ? 'Unable to load files.' : 'Loading…'}</p>
        {:else if !revision}
          <h1>{paths.length ? 'Page not found' : title}</h1>
          <p>{paths.length ? 'Choose another file from the navigation.' : 'This library is empty.'}</p>
          {#if editable}<button class="primary" disabled={busy} onclick={() => ask('New file')}>New file</button>{/if}
        {:else if loaded.error}
          <div role="alert">{loaded.error} <button onclick={() => { retry++; refresh() }}>Retry</button></div>
        {:else}
          {#key `${path}:${loaded.revision}`}
            {#if loaded.image}
              <img src={loaded.image} alt={parts.at(-1)}/>
            {:else if loaded.text !== undefined}
              <div use:discuss={path}>
                <FileEditor {path} value={loaded.text} readonly onlink={link} {resolveImage}/>
              </div>
            {:else}
              <h1>{parts.at(-1)}</h1><p>No preview for this file type.</p>
            {/if}
            <div class="metadata">
              {#if loaded.updatedAt}Updated {new Date(loaded.updatedAt).toLocaleString()}{/if}
              <span title={loaded.revision}>Revision {loaded.revision.slice(0, 8)}</span>
            </div>
          {/key}
        {/if}
      </div>
    </article>
  </main>

  <dialog data-feedback-private bind:this={dialog} aria-labelledby="action" oncancel={event => { if (busy) event.preventDefault() }}>
    <form onsubmit={event => { event.preventDefault(); run(action) }}>
      <h2 id="action">{action}</h2>
      {#if action === 'Discard' || action === 'Delete'}
        <p>{action === 'Delete' ? 'Permanently delete' : 'Discard your changes to'} <strong>{path}</strong>?</p>
      {:else}
        <label>File path<input required bind:value={destination} placeholder="guides/getting-started.md"/></label>
      {/if}
      {#if dialogError}<div role="alert">{dialogError}</div>{/if}
      <div class="actions">
        <button disabled={busy} type="button" onclick={() => dialog.close()}>Cancel</button>
        <button disabled={busy} class="primary" class:danger={action === 'Delete' || action === 'Discard'}>{action}</button>
      </div>
    </form>
  </dialog>
</div>
