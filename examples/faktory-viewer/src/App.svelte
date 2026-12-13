<script>
  import { onMount } from 'svelte'
  import { mcp, savePdf } from 'shell:bridge'
  import { mountGlbViewer } from 'shell:geometry'
  import { mountPdfViewer } from 'shell:pdf'
  import { navigation } from 'shell:navigation'
  import './style.css'

  const catalog = 'faktory://models'
  const server = mcp.server('faktory')
  const mime = 'model/gltf-binary'
  const outputPath = (id, output, version, view = '') => `/models/${encodeURIComponent(id)}` +
    (version ? `/releases/${encodeURIComponent(version)}` : '') +
    (output ? `/outputs/${encodeURIComponent(output)}` : '') + (view ? `/${view}` : '')

  let route = $state(navigation.current())
  let ready = $state(false)
  let accessError = $state('')
  let models = $state(null)
  let listError = $state('')
  let detail = $state.raw(null)
  let detailError = $state('')
  let releaseList = $state.raw(null)
  let releaseDetail = $state.raw(null)
  let releaseListError = $state('')
  let releaseError = $state('')
  let host = $state(null)
  let viewer = $state.raw(null)
  let viewportError = $state('')
  let meshError = $state('')
  let displayedUri = $state('')
  let retry = $state(0)

  let images = $state({})
  let reader = $state(null)
  let zoom = $state(1)
  let pdfHost = $state(null)
  let pdf = $state.raw(null)
  let pdfBytes = $state.raw(null)
  let saveError = $state('')
  let failedPdf = $state('')
  let query = $state('')
  let matches = $state('')
  let searchId = 0
  const selection = $derived(route.match(/^\/models\/([a-z0-9-]+)(?:\/releases\/(\d+\.\d+\.\d+))?(?:\/outputs\/([a-z0-9-]+))?(?:\/(drawing|instructions)(?:\/([1-8]))?)?\/?$/))
  const modelId = $derived(selection?.[1])
  const version = $derived(selection?.[2])
  const outputId = $derived(selection?.[3])
  const view = $derived(selection?.[4] ?? '')
  const page = $derived(Number(selection?.[5] ?? 1))
  const current = $derived(detail?.model.id === modelId ? detail : null)
  const model = $derived(current?.model)
  const releases = $derived(releaseList?.model_id === modelId ? releaseList?.releases ?? [] : [])
  const release = $derived(releaseDetail?.model_id === modelId && releaseDetail?.version === version ? releaseDetail : null)
  const index = $derived(version ? release : current)
  const outputs = $derived(index?.glb_outputs ?? [])
  const primary = $derived((version ? outputs : model?.current_successful_outputs)?.find(output => output.primary)?.output_id)
  const selected = $derived(outputs.find(output => output.output_id === (outputId ?? primary ?? outputs[0]?.output_id)))
  const parts = $derived(index?.print_outputs ?? [])
  const printSet = $derived(index?.print_set_uri)
  let printOpen = $state(false)
  let printLinks = $state([])
  let printError = $state('')
  let printRetry = $state(0)
  const printKey = $derived(JSON.stringify([route, printSet, parts.map(part => part.uri)]))
  const uri = $derived(selected?.uri)
  const drawings = $derived(index?.drawing_outputs?.filter(item => item.mimeType === 'image/png') ?? [])
  const sheets = $derived(index?.instruction_outputs?.filter(item => item.mimeType === 'image/png') ?? [])
  const sheetUri = $derived(sheets.find(item => (item.page ?? 1) === page)?.uri)
  const pdfUri = $derived(view === 'instructions' && index?.instruction_pdf?.mimeType === 'application/pdf'
    ? index.instruction_pdf.uri : null)
  const sheetPath = number => outputPath(modelId, primary, version, 'instructions') + (number > 1 ? `/${number}` : '')
  const drawing = $derived(drawings.find(item => item.output_id === selected?.output_id))
  const pages = $derived(view === 'instructions' ? sheets : view === 'drawing' && drawing ? [drawing] : [])
  const documentUri = $derived(pages[0]?.uri)
  const pageName = $derived(view === 'instructions' ? 'Instructions' : `${selected?.output_id} drawing`)
  const stale = $derived(Boolean(model?.current_successful_source_revision &&
    model.current_successful_source_revision !== model.desired_source_revision))

  onMount(() => {
    const off = navigation.subscribe(next => { route = next })
    let active = true
    mcp.ready().then(() => {
      if (!active) return
      if (mcp.servers().includes('faktory')) ready = true
      else accessError = 'Faktory access is unavailable. Open this draft from Artifacts and review its connection.'
    }).catch(() => {
      if (active) accessError = 'Faktory access is unavailable. Open this draft from Artifacts and review its connection.'
    })
    return () => { active = false; off() }
  })

  async function jsonResource(uri, signal) {
    const result = await server.readResource({ uri }, { signal })
    const item = result.contents?.find(item => item.uri === uri && item.mimeType === 'application/json')
    return JSON.parse(item?.text ?? '')
  }

  $effect(() => {
    printKey
    printOpen = false
  })

  $effect(() => {
    if (!printOpen) return
    const [, set, resources] = JSON.parse(printKey)
    printRetry
    const controller = new AbortController()
    const { signal } = controller
    printLinks = []
    printError = ''
    let timer
    async function prepare() {
      const links = []
      for (const resource of [...(set ? [set] : []), ...resources]) {
        const { url, filename } = await jsonResource(resource, signal)
        if (signal.aborted) return
        const target = new URL(url)
        const local = ['127.0.0.1', 'localhost', '[::1]'].includes(target.hostname)
        if (target.username || target.password ||
            !(target.protocol === 'https:' || (local && target.protocol === 'http:'))) throw Error()
        if (target.pathname !== '/print') throw Error()
        target.pathname = '/print/save'
        links.push({ url: target.href, filename, all: resource === set })
      }
      printLinks = links
      timer = setTimeout(() => { printOpen = false }, 240000)
    }
    prepare().catch(() => {
      if (!signal.aborted) printError = 'Could not prepare downloads.'
    })
    return () => { controller.abort(); clearTimeout(timer) }
  })

  $effect(() => {
    if (!ready || modelId) return
    retry
    listError = ''
    const controller = new AbortController()
    jsonResource(catalog, controller.signal).then(result => {
      if (!controller.signal.aborted) models = result.models
    }).catch(() => {
      if (!controller.signal.aborted) listError = 'Could not load the model list.'
    })
    return () => controller.abort()
  })

  $effect(() => {
    const id = modelId
    if (!id || !ready) return
    retry
    detailError = ''
    const controller = new AbortController()
    let pending = false
    async function refresh() {
      if (pending) return
      pending = true
      try {
        const result = await jsonResource(`${catalog}/${id}`, controller.signal)
        if (!controller.signal.aborted) {
          detail = result
          detailError = ''
        }
      } catch {
        if (!controller.signal.aborted) detailError = 'Could not refresh this model.'
      } finally {
        pending = false
      }
    }
    void refresh()
    const interval = setInterval(refresh, 5000)
    return () => { clearInterval(interval); controller.abort() }
  })

  $effect(() => {
    const endpoint = current?.releases_uri
    if (!endpoint || !ready) return
    retry
    releaseListError = ''
    const controller = new AbortController()
    const { signal } = controller
    jsonResource(endpoint, signal).then(result => {
      if (!signal.aborted) releaseList = result
    }).catch(() => {
      if (!signal.aborted) releaseListError = 'Could not load published releases.'
    })
    return () => controller.abort()
  })

  $effect(() => {
    const id = modelId
    const number = version
    releaseError = ''
    if (!ready || !id || !number) return
    retry
    const controller = new AbortController()
    const { signal } = controller
    jsonResource(`${catalog}/${id}/releases/${number}/outputs`, signal).then(result => {
      if (!signal.aborted) releaseDetail = result
    }).catch(() => {
      if (!signal.aborted) releaseError = 'Could not load this release.'
    })
    return () => controller.abort()
  })

  $effect(() => {
    const canonical = view === 'instructions' ? primary : selected?.output_id
    if (view === 'instructions' && primary && (canonical !== outputId || page > Math.max(1, sheets.length))) {
      navigation.replace(sheetPath(sheetUri ? page : 1))
    } else if (canonical && canonical !== outputId) navigation.replace(outputPath(modelId, canonical, version, view))
  })

  function decode(blob) {
    return Uint8Array.fromBase64
      ? Uint8Array.fromBase64(blob, { lastChunkHandling: 'strict' })
      : Uint8Array.from(atob(blob), character => character.charCodeAt(0))
  }

  async function findText(direction, term = query.trim()) {
    const id = ++searchId
    matches = ''
    try {
      const result = await pdf.search(term, direction)
      if (id === searchId && term) matches = `${result.current} / ${result.total}`
    } catch {
      if (id === searchId) matches = 'Search failed'
    }
  }

  $effect(() => {
    const target = pdfUri
    const element = pdfHost
    const initialPage = page
    if (!target || !element) return
    const controller = new AbortController()
    const { signal } = controller
    let instance
    zoom = 1
    query = ''
    matches = ''
    async function load() {
      try {
        const result = await server.readResource({ uri: target }, { signal })
        if (signal.aborted) return
        const item = result.contents?.find(item => item.uri === target && item.mimeType === 'application/pdf')
        if (!item?.blob) throw new Error('Missing PDF')
        const bytes = decode(item.blob)
        instance = await mountPdfViewer(element, bytes, { signal, page: initialPage })
        if (signal.aborted) return instance.dispose()
        pdf = instance
        pdfBytes = bytes
      } catch {
        if (!signal.aborted) failedPdf = target
      }
    }
    void load()
    return () => {
      searchId++
      controller.abort()
      instance?.dispose()
      pdfBytes = null
      saveError = ''
      pdf = null
    }
  })

  $effect(() => { pdf?.setZoom(zoom) })

  $effect(() => {
    const targetDocument = documentUri
    images = {}
    zoom = 1
    if (!reader || !targetDocument || !ready) return
    const controller = new AbortController()
    const { signal } = controller
    const observer = new IntersectionObserver(entries => {
      for (const entry of entries) {
        if (!entry.isIntersecting || signal.aborted) continue
        observer.unobserve(entry.target)
        const target = entry.target.dataset.uri
        async function load() {
          images[target] = null
          try {
            const result = await server.readResource({ uri: target }, { signal })
            if (signal.aborted) return
            const item = result.contents?.find(item => item.uri === target && item.mimeType === 'image/png')
            if (!item?.blob) throw new Error('Missing PNG')
            images[target] = { src: `data:image/png;base64,${item.blob}`, load }
          } catch {
            if (!signal.aborted) images[target] = { load }
          }
        }
        load()
      }
    }, { rootMargin: '600px 0px' })
    for (const child of reader.children) observer.observe(child)
    return () => {
      observer.disconnect()
      controller.abort()
    }
  })

  $effect(() => {
    if (reader && view === 'instructions' && page > 1 && sheetUri) {
      reader.children[page - 1]?.scrollIntoView({ block: 'start' })
    }
  })

  $effect(() => {
    if (!host) return
    viewportError = ''
    let instance
    try {
      instance = mountGlbViewer(host, { background: null, surface: '#709bca', rim: '#edf7ff' })
      viewer = instance
    } catch {
      viewportError = 'This browser could not start WebGL.'
      return
    }
    return () => { instance.dispose(); viewer = null; displayedUri = '' }
  })

  $effect(() => {
    const instance = viewer
    const target = uri
    if (!instance) return
    retry
    meshError = ''
    displayedUri = ''
    void instance.setGlb(null)
    if (!target) return
    const controller = new AbortController()
    const { signal } = controller
    async function load() {
      try {
        const result = await server.readResource({ uri: target }, { signal })
        if (signal.aborted) return
        const item = result.contents?.find(item => item.uri === target && item.mimeType === mime)
        if (typeof item?.blob !== 'string') throw new Error('Missing GLB')
        const bytes = decode(item.blob)
        await instance.setGlb(bytes, { signal })
        if (!signal.aborted) displayedUri = target
      } catch {
        if (!signal.aborted) meshError = 'Could not display this output.'
      }
    }
    void load()
    return () => controller.abort()
  })

  function modelPath(row) {
    const primary = row.current_successful_outputs?.find(output => output.primary)?.output_id
    return outputPath(row.id, primary)
  }

  function status(row) {
    return { READY: 'Ready', PENDING: 'Queued', RENDERING: 'Rendering', FAILED: 'Render failed' }[row.render_state] ?? row.render_state
  }
</script>

<svelte:head><title>{model ? `${model.name} · Faktory Viewer` : 'Faktory Viewer'}</title></svelte:head>

<header class="topbar">
  <a class="brand" href={navigation.href('/')}>
    <svg viewBox="0 0 24 24" width="25" height="25" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
      <path d="m12 2 9 5v10l-9 5-9-5V7l9-5Zm-9 5 9 5 9-5m-9 5v10M7.5 4.5l9 5"/>
    </svg>
    Faktory <span>Viewer</span>
  </a>
  <span class="stamp">CAD / Night</span>
</header>

<main>
  {#if accessError}
    <p class="notice" role="alert">{accessError}</p>
  {:else if !ready}
    <p class="notice" role="status">Connecting to Faktory…</p>
  {:else if modelId}
    <a class="back" href={navigation.href('/')}>← All models</a>
    {#if model}
      <div class="heading">
        <div><p class="eyebrow">{model.id}</p><h1>{model.name}</h1></div>
        {#if version}
          {#if release}<span class="tag">Published release</span>{/if}
        {:else}
          <span class="tag" class:warning={stale || model.render_state === 'FAILED'}>{status(model)}</span>
        {/if}
      </div>
      {#if !version && stale}
        <p class="notice" role="status">
          {model.render_state === 'FAILED' ? 'The latest render failed. The last successful output remains available.' : 'A new render is in progress. The last successful output remains available.'}
        </p>
      {/if}
      {#if detailError}<p class="notice" role="alert">{detailError}</p>{/if}
      {#if releaseListError}
        <p class="notice" role="alert">{releaseListError} <button onclick={() => retry++}>Retry</button></p>
      {/if}
      <nav aria-label="Model views">
        {#each [['', '3D model'], ['drawing', 'Drawing'], ['instructions', 'Instructions']] as [mode, title]}
          {@const target = mode === 'instructions' ? primary : mode === 'drawing' && !drawing ? drawings[0]?.output_id : selected?.output_id}
          <a aria-current={view === mode ? 'page' : undefined} href={navigation.href(outputPath(modelId, target, version, mode))}>{title}</a>
        {/each}
      </nav>
      <div class="toolbar">
        <label>Version
          <select value={version ?? ''} onchange={event => navigation.push(outputPath(modelId, null, event.currentTarget.value, view))}>
            <option value="">Current</option>
            {#if version && !releases.some(({ release }) => release.version === version)}
              <option value={version}>{version}</option>
            {/if}
            {#each releases as { release } (release.version)}
              <option value={release.version}>{release.version}</option>
            {/each}
          </select>
        </label>
        {#if outputs.length && view !== 'instructions'}
          <label>Output
            <select value={selected?.output_id ?? ''} onchange={event => navigation.push(outputPath(modelId, event.currentTarget.value, version, view))}>
              {#if !selected}<option value="" disabled>Choose an output</option>{/if}
              {#each outputs as output (output.output_id)}
                <option value={output.output_id}>{output.output_id}{output.output_id === primary ? ' · primary' : ''}</option>
              {/each}
            </select>
          </label>
          {#if !view}<button class="fit" disabled={!uri || displayedUri !== uri} onclick={() => viewer?.fit()}>Fit model</button>{/if}
        {/if}
        {#if parts.length}
          <button class="save" aria-expanded={printOpen} onclick={() => printOpen = !printOpen}>Download STL</button>
        {/if}
        {#if pdfBytes}
          <button class="save" onclick={async () => {
            saveError = ''
            const stem = model.name.toLowerCase().replace(/[^a-z0-9]+/g, '-').slice(0, 80).replace(/^-|-$/g, '')
            try { await savePdf(pdfBytes, `${stem || modelId}-instructions`) }
            catch (error) { saveError = error.message }
          }}>Save PDF</button>
        {/if}
        {#if pdf || (pages.length && (!pdfUri || failedPdf === pdfUri))}
          <div class="zoom">
            <button aria-label="Zoom out" disabled={zoom <= 1} onclick={() => zoom -= 0.5}>−</button>
            <button aria-label="Fit page width" onclick={() => zoom = 1}>{zoom * 100}%</button>
            <button aria-label="Zoom in" disabled={zoom >= 4} onclick={() => zoom += 0.5}>+</button>
          </div>
        {/if}
      </div>
    {/if}
    {#if printOpen}
      <div class="exports notice" aria-live="polite">
        {#if printError}
          {printError}<button onclick={() => printRetry++}>Retry</button>
        {:else if !printLinks.length}
          Preparing downloads…
        {:else}
          {#each printLinks as link}
            <a href={link.url} target="_blank" rel="noopener noreferrer">{link.all ? `All printable parts (${parts.length}) · ZIP` : link.filename}</a>
          {/each}
        {/if}
      </div>
    {/if}
    {#if !view}
    <div class="stage" hidden={!selected || Boolean(viewportError)}>
      <div class="viewport" bind:this={host}></div>
      {#if selected && displayedUri !== uri && !meshError}
        <p class="overlay" role="status">Loading {selected.output_id}…</p>
      {/if}
    </div>
    {#if selected && !viewportError}<p class="help">Drag to orbit · Right-drag to pan · Scroll or pinch to zoom</p>{/if}
    {/if}
    {#if !model}
      <p class="notice" role="status">{detailError || 'Loading model…'}</p>
    {:else if version && releaseError}
      <p class="notice" role="alert">{releaseError} <button onclick={() => retry++}>Retry</button></p>
    {:else if version && !release}
      <p class="notice" role="status">Loading release…</p>
    {:else if !outputs.length}
      <p class="notice" role="status">No successful render yet.</p>
    {:else if !selected && view !== 'instructions'}
      <p class="notice" role="status">This output is no longer available. Choose another output.</p>
    {:else if view}
      {#if pdfUri && failedPdf !== pdfUri}
        {#if saveError}<p class="notice" role="alert">{saveError}</p>{/if}
        <form class="find" onsubmit={event => { event.preventDefault(); findText(1) }}>
          <input type="search" placeholder="Find in instructions" aria-label="Find in instructions" bind:value={query}
            disabled={!pdf} oninput={() => findText(1, '')} />
          <span aria-live="polite">{matches}</span>
          <button type="button" disabled={!pdf || !query.trim()} aria-label="Previous match" onclick={() => findText(-1)}>↑</button>
          <button disabled={!pdf || !query.trim()} aria-label="Next match">↓</button>
        </form>
        {#if !pdf}<p class="notice" role="status">Loading PDF…</p>{/if}
        {#key pdfUri}
          <div bind:this={pdfHost} class="page portrait" role="region" aria-label="Instruction PDF"></div>
        {/key}
      {:else if !pages.length}
        <p class="notice">{view === 'instructions' ? 'No instruction sheet for this version.' : 'No drawing for this output.'}</p>
      {:else}
        {#if pdfUri}
          <p class="notice" role="alert">Showing images because the PDF could not load. <button onclick={() => failedPdf = ''}>Retry PDF</button></p>
        {/if}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard users scroll the zoomed document.) -->
        <div bind:this={reader} class="page" class:portrait={view === 'instructions'} tabindex="0" role="region" aria-label={pageName}>
          {#each pages as item, i (item.uri)}
            {@const image = images[item.uri]}
            <div class="stage sheet" data-uri={item.uri} style:width={`${zoom * 100}%`}>
              {#if image?.src}
                <img src={image.src} alt={`${model.name} · ${pageName} · ${i + 1} of ${pages.length}`}
                  onerror={() => images[item.uri] = { load: image.load }} />
              {:else if image}
                <p class="notice" role="alert">Could not load page {i + 1}. <button onclick={image.load}>Retry</button></p>
              {:else}
                <p class="notice" role="status">Loading page {i + 1}…</p>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    {:else if viewportError || meshError}
      <div class="notice" role="alert">
        {viewportError || meshError}
        {#if meshError}<button onclick={() => retry++}>Retry</button>{/if}
      </div>
    {/if}
  {:else if route === '/'}
    <p class="eyebrow">Model library</p>
    <h1>Faktory models</h1>
    <p class="help">Explore 3D models, dimensioned drawings and assembly instructions.</p>
    {#if listError}
      <div class="notice" role="alert">{listError} <button onclick={() => retry++}>Retry</button></div>
    {:else if !models}
      <p class="notice" role="status">Loading models…</p>
    {:else if !models.length}
      <p class="notice">Faktory has no models yet.</p>
    {:else}
      <ul class="models">
        {#each models as { model: row }, i (row.id)}
          <li><a href={navigation.href(modelPath(row))}>
            <span class="eyebrow">{String(i + 1).padStart(2, '0')} / {status(row)}</span>
            <strong>{row.name}</strong>
            <span class="meta">3D{row.current_successful_outputs?.some(o => o.drawing) ? ' / Drawings' : ''}{row.current_successful_outputs?.some(o => o.instructions) ? ' / Instructions' : ''}</span>
          </a></li>
        {/each}
      </ul>
    {/if}
  {:else}
    <a class="back" href={navigation.href('/')}>← All models</a>
    <p class="notice">This page does not exist.</p>
  {/if}
</main>
