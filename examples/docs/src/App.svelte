<script>
  import { onMount } from 'svelte'
  import { SvelteMap, SvelteSet } from 'svelte/reactivity'
  import { mcp } from 'shell:bridge'
  import { navigation } from 'shell:navigation'
  import { config } from 'shell:config'
  import { FileEditor } from 'shell:editor'
  import { createFeedback } from 'artifact:feedback'
  import { createComments } from 'artifact:comments'
  import { changes, destination as resolveLink, encode, imageType, preview, referringPages, resolve, route, tree, valid } from './files.js'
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
  const pages = new SvelteMap()
  const positions = new Map()
  let tabs = $state.raw([])
  let recent = $state.raw([])
  let palette, commandInput
  let command = $state('')
  let choice = $state(0)
  let focus = $state(false)
  let collapsedNav = $state(false)
  let split = $state(false)
  let reading = $state(false)
  let showOutline = $state(true)
  let location = $state(navigation.current())
  let target = $derived(resolve(home, location, home))
  let path = $derived(target?.path ?? '')
  let parts = $derived(path.split('/'))
  let commentScope = $state('document')
  let query = $state('')
  let mobile = $state(false)
  let files = $state.raw(new Map())
  let paths = $derived([...new Set([...files.keys(), ...drafts.keys()])].sort((a, b) => a.localeCompare(b)))
  function matches(name, search) {
    return `${name} ${pages.get(name)?.title ?? ''}`.toLowerCase().includes(search.trim().toLowerCase())
  }
  let listing = $derived(tree(paths.filter(name => matches(name, query)), ''))
  let revision = $derived(files.get(path)?.revision)
  let draft = $derived(drafts.get(path))
  let conflict = $derived(draft && draft.revision !== revision)
  let editing = $derived(!!draft)
  let dirty = $derived([...drafts.values()].some(d => d.original !== d.text))
  $effect(() => navigation.setDirty(dirty))
  let response = $state.raw()
  let loaded = $derived(response?.name === path && response.rev === revision ? response : undefined)
  let outline = $derived(!draft && loaded && pages.get(path)?.headings)
  let backlinks = $derived(referringPages(pages, path, home, files))
  let difference = $derived(conflict && loaded?.text !== undefined && changes(loaded.text, draft.text))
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

  let commands = $derived.by(() => {
    const actions = [
      [focus ? 'Exit focus' : 'Focus document', () => { focus = !focus }],
      ['Refresh files', () => { retry++; refresh() }],
      ['Open comments', openComments]
    ]
    if (editable && ready && !busy) {
      actions.push(['New file', () => ask('New file')])
      if (draft) {
        actions.push(['Read draft', () => reading = true], ['Split preview', () => { split = true; reading = false }])
        if (!conflict) actions.push(['Save file', () => run('Save')])
      } else if (loaded?.text !== undefined) actions.push(['Edit file', edit])
    }
    return [
      ...actions.filter(([label]) => label.toLowerCase().includes(command.trim().toLowerCase())),
      ...paths.filter(name => matches(name, command)).map(name => [name, () => go(route(name))])
    ]
  })

  function openPalette() {
    command = ''
    choice = 0
    mobile = false
    palette.showModal()
    commandInput.focus()
  }

  function choose(index) {
    const action = commands[index]
    if (!action) return
    palette.close()
    action[1]()
  }

  function trackTabs(name, rev) {
    if (!name || (!rev && !drafts.has(name))) return
    if (!tabs.includes(name)) tabs = [...tabs, name]
    recent = [name, ...recent.filter(p => p !== name)].slice(0, 6)
  }

  function closeTab(name) {
    if (drafts.has(name)) return
    const remaining = tabs.filter(p => p !== name)
    if (name === path) go(route(remaining.at(-1) ?? home))
    tabs = remaining
  }

  function prune(next) {
    for (const [name, buffer] of drafts) {
      if (buffer.text === buffer.original && buffer.revision !== next.get(name)?.revision) drafts.delete(name)
    }
    const keep = name => next.has(name) || drafts.has(name)
    tabs = tabs.filter(keep)
    recent = recent.filter(name => next.has(name))
    for (const [name, page] of pages) {
      if (next.get(name)?.revision !== page.revision) pages.delete(name)
    }
    for (const name of positions.keys()) if (!keep(name)) positions.delete(name)
    const revisions = new Set([...next.values()].map(obj => obj.revision))
    images = new Map([...images].filter(([id]) => revisions.has(id)))
  }

  function openComments() {
    const directory = path.slice(0, path.lastIndexOf('/') + 1)
    if (commentScope === 'document') comments.openPanel({ resourceId: path })
    else if (commentScope === 'directory') comments.openPanel({ pathPrefix: route(directory) })
    else comments.openPanel()
  }

  function discuss(node, { name, rev }) {
    const markdown = node.querySelector('.markdown')
    if (!markdown) return
    let attachment
    function attach() {
      if (!markdown.childElementCount) return
      observer.disconnect()
      const headings = [...markdown.querySelectorAll('h1,h2,h3,h4,h5,h6')].map(h => ({
        level: Number(h.localName[1]), title: h.textContent, id: h.id
      }))
      const links = [...markdown.querySelectorAll('a[href]')].map(a => a.getAttribute('href'))
      if (files.get(name)?.revision === rev) pages.set(name, { title: headings[0]?.title, headings, links, revision: rev })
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
      prune(next)
      trackTabs(path, revision)
      ready = true
      syncError = ''
    } catch (e) {
      if (id === generation && !signal.aborted) {
        files = new Map()
        prune(files)
        ready = false
        syncError = String(e)
      }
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
      if (article) positions.set(path, article.scrollTop)
      dialog.close()
      error = ''
      const previous = path
      location = next
      if (previous !== path) reading = false
      trackTabs(path, revision)
      requestAnimationFrame(() => document.querySelector('.docs .tabs [aria-current]')?.scrollIntoView({ block:'nearest', inline:'nearest' }))
    }
    mobile = false
    for (let i = 1; i < parts.length; i++) collapsed.delete(parts.slice(0, i).join('/') + '/')
  }

  function go(next) {
    select(next)
    navigation.push(next)
  }

  function link(href) {
    const dest = resolveLink(path, href, home, files)
    if (!dest) {
      error = 'This link points outside the documentation.'
      return
    }
    go(route(dest.path) + dest.fragment)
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
    void retry
    response = undefined
    if (!rev || (editing && !conflict)) return
    let active = true
    call('read_object', { key: key(name), revision: rev }).then(({ object, data }) => {
      if (active && object.revision === rev) response = { ...preview(name, object, data), ...object, name, rev }
    }).catch(e => {
      if (active) {
        pages.delete(name)
        response = { error: String(e), name, rev }
      }
    })
    return () => active = false
  })

  $effect(() => {
    const hash = target?.fragment
    if ((!loaded && !editing) || hash?.startsWith('#comment=')) return
    const name = path
    if (!hash || editing) {
      const top = positions.get(name) ?? 0
      article.scrollTop = top
      const observer = new ResizeObserver(() => {
        if (article.scrollTop < top) article.scrollTop = top
        if (article.scrollTop >= top) observer.disconnect()
      })
      if (top) observer.observe(article.firstElementChild)
      return () => observer.disconnect()
    }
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
    reading = false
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
    if (busy || !editable || (label === 'Save' && (!draft || conflict))) return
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
        if (value.text !== value.original) {
          await call('put_object', { ...source, contentType: value.contentType, data: encode(new TextEncoder().encode(value.text)) })
        }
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
    if (event.defaultPrevented || event.composedPath().some(node => node instanceof ShadowRoot)) return
    if (palette.open) {
      if (event.target !== commandInput) return
      if (event.key === 'Enter') {
        event.preventDefault()
        choose(choice)
      } else if (commands.length && ['ArrowUp', 'ArrowDown'].includes(event.key)) {
        event.preventDefault()
        choice = (choice + (event.key === 'ArrowDown' ? 1 : -1) + commands.length) % commands.length
        requestAnimationFrame(() => palette.querySelector('[aria-current]')?.scrollIntoView({ block:'nearest' }))
      }
      return
    }
    if (dialog.open) return
    if (event.key === 'Escape') {
      if (mobile) mobile = false
      else focus = false
    }
    if (!(event.ctrlKey || event.metaKey)) return
    if (event.key === 's' && draft) {
      event.preventDefault()
      if (!conflict) run('Save')
    } else if (event.key.toLowerCase() === 'p') {
      event.preventDefault()
      openPalette()
    } else if (event.key === 'k') {
      event.preventDefault()
      focus = collapsedNav = false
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

<div class="docs" class:mobile class:focus class:collapsedNav>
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
    {#if recent.length && !query}
      <div class="section">Recent</div>
      <div class="recent">
        {#each recent as name}
          <button title={name} onclick={() => go(route(name))}>{name.split('/').at(-1)}</button>
        {/each}
      </div>
    {/if}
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
      <button class="menu" aria-label="Toggle navigation" onclick={() => {
        if (window.matchMedia('(max-width: 760px)').matches) {
          mobile = !mobile
          if (mobile) requestAnimationFrame(() => search.focus())
        } else collapsedNav = !collapsedNav
        focus = false
      }}>
        <svg width="18" height="18" viewBox="0 0 18 18"><path d="M1 4h16M1 9h16M1 14h16"/></svg>
      </button>
      <div class="crumbs">
        {#each parts as part, i}
          {#if i < parts.length - 1}
            <button onclick={() => { query = parts.slice(0, i + 1).join('/') + '/'; focus = collapsedNav = false; mobile = true }}>{part}</button>
            <span>/</span>
          {:else}<strong>{part}</strong>{/if}
        {/each}
      </div>
      <button aria-keyshortcuts="Control+p Meta+p" onclick={openPalette}>Commands</button>
      <button aria-pressed={focus} onclick={() => focus = !focus}>{focus ? 'Exit focus' : 'Focus'}</button>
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
        <button class="primary" disabled={busy || !ready} onclick={() => conflict ? ask('Save copy') : run('Save')}>
          {conflict ? 'Save copy' : 'Save'}
        </button>
      {:else if editable && loaded?.revision}
        <button disabled={busy} onclick={() => ask('Rename')}>Rename</button>
        <button disabled={busy} onclick={() => ask('Delete')}>Delete</button>
        {#if loaded.text !== undefined}<button class="primary" disabled={busy} onclick={edit}>Edit</button>{/if}
      {/if}
    </header>
    {#if tabs.length}
      <div class="tabs" role="navigation" aria-label="Open files">
        {#each tabs as name (name)}
          {@const buffer = drafts.get(name)}
          <div>
            <button title={name} aria-current={name === path ? 'page' : undefined} onclick={() => go(route(name))}>
              {name}{buffer && buffer.original !== buffer.text ? ' · Unsaved' : ''}
            </button>
            {#if !buffer && (tabs.length > 1 || name !== home)}
              <button aria-label={`Close ${name}`} onclick={() => closeTab(name)}>×</button>
            {/if}
          </div>
        {/each}
      </div>
    {/if}
    <div class="modes">
      {#if editing}
        <button aria-pressed={!reading && !split} onclick={() => { reading = split = false }}>Write</button>
        <button aria-pressed={reading} onclick={() => reading = true}>Read</button>
        <button aria-pressed={!reading && split} onclick={() => { split = true; reading = false }}>Split preview</button>
      {:else if outline?.length || backlinks.length}
        <button aria-expanded={showOutline} onclick={() => showOutline = !showOutline}>Outline &amp; links</button>
      {/if}
      {#if draft || loaded?.revision}
        <small>{draft && draft.original !== draft.text ? 'Unsaved · ' : ''}Revision {(draft ?? loaded).revision.slice(0,8)}</small>
      {/if}
    </div>
    {#if syncError || error}<div role="alert" data-feedback-private>{syncError || error}</div>{/if}
    {#if conflict}
      <div role="alert">The saved file {revision ? 'changed' : 'is unavailable'}. {ready ? 'Save a copy to keep your draft.' : 'Your draft is still here. Refresh to retry.'}</div>
    {/if}
    <article bind:this={article}>
      <div class="page" class:wide={draft && split && !reading}>
        {#if conflict && revision}
          <details open data-feedback-private class="compare">
            <summary>Compare with revision {revision.slice(0, 8)}</summary>
            {#if difference}
              {#if loaded.text === draft.text}<p>Contents match.</p>
              {:else}
                <p>Changed section from line {difference.line}</p>
                <strong>Saved</strong><pre>{difference.before}</pre>
                <strong>Draft</strong><pre>{difference.after}</pre>
              {/if}
            {:else}<p>{loaded?.error || (loaded ? 'No text preview.' : 'Loading…')}</p>{/if}
          </details>
        {/if}
        {#each drafts as [name, buffer] (name)}
          <div hidden={path !== name} class:split={split && !reading} data-feedback-private>
            <div hidden={reading} inert={busy || path !== name}>
              <FileEditor path={name} label={name.split('/').at(-1)} value={buffer.text} readonly={false}
                onchange={text => drafts.set(name, { ...buffer, text })} onlink={link} resolveImage={path === name ? resolveImage : () => ''}/>
            </div>
            {#if path === name && (split || reading)}
              <div class="preview">
                <FileEditor {path} value={buffer.text} readonly onlink={link} {resolveImage}/>
              </div>
            {/if}
          </div>
        {/each}
        {#if !editing}
        {#if !ready || (revision && !loaded)}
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
              <div use:discuss={{ name: path, rev: loaded.revision }}>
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
        {/if}
      </div>
      {#if !editing && !focus && showOutline && (outline?.length || backlinks.length)}
        <nav class="context" aria-label="Document context">
          {#if outline?.length}
            <div class="section">On this page</div>
            {#each outline as item}
              <button style:padding-left={`${item.level * 8}px`} onclick={() => go(route(path) + '#' + encodeURIComponent(item.id))}>{item.title}</button>
            {/each}
          {/if}
          <div class="section">Links from visited pages</div>
          {#each backlinks as name}
            <button onclick={() => go(route(name))}>{pages.get(name)?.title || name}<small>{name}</small></button>
          {:else}<small>None yet</small>{/each}
        </nav>
      {/if}
    </article>
  </main>

  <dialog class="palette" aria-label="Commands and files" bind:this={palette} data-feedback-private>
    <label>Commands and files<input bind:this={commandInput} bind:value={command} oninput={() => choice = 0} placeholder="Find a command, title or path" /></label>
    <small>Arrow keys to select · Enter to open · Esc to close</small>
    <div>
      {#each commands as [label], index}
        <button aria-current={index === choice ? 'true' : undefined} onclick={() => choose(index)}>{label}</button>
      {:else}<p>No results.</p>{/each}
    </div>
    <button onclick={() => palette.close()}>Close</button>
  </dialog>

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
