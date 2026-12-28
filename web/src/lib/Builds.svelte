<script lang="ts">
  import { onDestroy } from 'svelte'
  import { artifacts, builds, queries } from './persistence'
  import { loadArtifacts, type Artifact } from './artifacts'
  import type { Build } from '../gen/artifacts/v1/build_pb'
  import BuildLogs from './BuildLogs.svelte'
  import { Button } from './ui'
  import { get, warnings } from './access'
  import { endpointBinding, endpointUrl, manifestPath, type reviewManifest } from './endpoints'

  let { artifact, userId, endpoint, version, origin, disabled, updated }: {
    artifact: Artifact
    userId: string
    endpoint?: Promise<ReturnType<typeof reviewManifest>>
    version: number
    origin?: string
    disabled: boolean
    updated: (rows: Artifact[]) => void
  } = $props()

  let history = $state.raw<Build[]>([])
  let active = $state('')
  let pending = $state('')
  let open = $state(false)
  let selected = $state('')
  let busy = $state(false)
  let error = $state('')
  let loadError = $state('')
  let refresh = $state(0)
  let pages = $state(1)
  let more = $state(false)
  let synced: string | undefined
  let artifactId = $derived(artifact.id)
  let previewWindow: Window | null = null
  let previewId = ''
  onDestroy(() => previewWindow?.close())
  const running = (build: Build) => ['queued', 'running'].includes(build.status)
  let current = $derived(history.find(b => b.version === version))
  let ready = $derived(history.find(b => b.version === version && b.status === 'succeeded'))
  let locked = $derived(disabled || busy)

  $effect(() => {
    refresh
    const id = artifactId
    const count = pages
    let stopped = false
    let timer: ReturnType<typeof setTimeout>
    async function read() {
      try {
        const rows: Build[] = []
        let cursor = ''
        for (let i = 0; i < count; i++) {
          const page = await queries.fetchQuery({
            queryKey: ['builds', id, cursor],
            queryFn: ({ signal }) => builds.listBuilds({ artifactId: id, cursor }, { signal }),
          })
          if (stopped) return
          if (!i) {
            active = page.activeId
            pending = page.pendingId
          }
          rows.push(...page.builds)
          cursor = page.nextCursor
          if (!cursor) break
        }
        more = !!cursor
        history = rows
        const preview = rows.find(b => b.id === previewId)
        if (previewWindow && preview && !running(preview)) {
          if (preview.status === 'succeeded' && origin && !previewWindow.closed) {
            previewWindow.location.replace(`${origin}/builds/${preview.id}/`)
          } else previewWindow.close()
          previewWindow = null
          previewId = ''
        }
        if (synced !== active) {
          const documents = await loadArtifacts()
          if (stopped) return
          updated(documents)
          synced = active
        }
        loadError = ''
      } catch (e) {
        if (stopped) return
        loadError = e instanceof Error ? e.message : 'Could not load builds.'
      }
      timer = setTimeout(read, pending || history.some(running) ? 1000 : 10000)
    }
    void read()
    return () => { stopped = true; clearTimeout(timer) }
  })

  async function act(action: 'build' | 'preview' | 'promote' | 'retry' | 'cancel', row?: Build) {
    if (busy) return
    error = ''
    busy = true
    open = true
    try {
      if (action === 'promote') {
        const target = artifact
        const number = version
        const review = await endpoint
        const notices: string[] = []
        if (review?.external) {
          const { principal } = await get<{ principal: string }>(`/access/artifact/${target.id}`)
          if (principal !== userId) throw Error('Only the artifact owner can publish an external endpoint.')
          notices.push(`Publish ${endpointUrl(target.id)} for external OAuth clients. Tools can act with the caller’s approved permissions.`)
        } else if (review) {
          notices.push('This endpoint will accept internal calls only. Any current external access will end.')
        } else if (target.promoted && target.versions[target.promoted - 1]?.files.some(f => f.path === manifestPath)) {
          notices.push('This version removes the active MCP endpoint. Clients will lose access.')
        }
        if (review?.summary) notices.push(review.summary)
        for (const row of target.versions[number - 1].bindings ?? []) {
          if (endpointBinding(row.connectionId)) notices.push(`${row.alias} calls ${row.connectionId} with the caller’s consent.`)
        }
        const messages = await warnings(`/notifications/impact/${target.id}/${number}`)
        if (number !== version || target.revision !== artifact.revision || disabled) {
          error = 'The selected version or artifact changed. Review it before promotion.'
          return
        }
        if (messages.length) notices.push(`Notification changes:\n${messages.join('\n')}`)
        if (notices.length && !confirm(`Review v${number}:\n\n${notices.join('\n\n')}\n\nPromote this version?`)) return
      }
      if (action === 'preview') {
        previewWindow?.close()
        previewId = ''
        previewWindow = window.open('about:blank', '_blank')
        if (previewWindow) {
          previewWindow.opener = null
          previewWindow.document.body.textContent = `Building v${version} for preview…`
        }
      }
      if (action === 'cancel' && row) await builds.cancelBuild({ id: row.id })
      else {
        const { build } = action === 'promote'
          ? await artifacts.promoteArtifactVersion({
              id: artifact.id, versionId: String(version), expectedRevision: String(artifact.revision),
            })
          : await builds.requestBuild({ artifactId: artifact.id, version: row?.version ?? version, force: action === 'retry' })
        selected = build?.id ?? ''
        if (action === 'preview') previewId = selected
      }
    } catch (e) {
      if (action === 'preview') previewWindow?.close()
      error = e instanceof Error ? e.message : 'Could not update build.'
    } finally {
      await queries.cancelQueries({ queryKey: ['builds', artifactId] })
      refresh++
      busy = false
    }
  }
</script>

{#snippet preview(build: Build)}
  <a href="{origin}/builds/{build.id}/" target="_blank" rel="noopener noreferrer">Preview v{build.version}</a>
{/snippet}

{#if active && origin}
  <a href="{origin}/" target="_blank" rel="noopener noreferrer">Open live</a>
{/if}
{#if origin && ready}
  {@render preview(ready)}
{:else if origin}
  <Button label={`Preview v${version}`} title="Build and open preview" variant="secondary" disabled={locked} onclick={() => act('preview')} />
{/if}
<Button label={`Build v${version}`} variant="secondary" disabled={locked || !!(current && running(current))} onclick={() => act('build')} />
<Button label={`Promote v${version}`} variant="secondary" disabled={locked || (!!pending && pending === current?.id)} onclick={() => act('promote')} />
<Button label={open ? 'Hide builds' : 'Builds'} variant="secondary" aria-expanded={open} onclick={() => { open = !open; refresh++ }} />
{#if error || loadError}<p role="alert">{error || loadError}</p>{/if}
{#if open}
  <section>
    <h2>Build history</h2>
    {#if !origin}<p>Assign an origin in Settings to preview builds and open the promoted version.</p>{/if}
    {#each history as row (row.id)}
      <article>
        <div>
          <strong>v{row.version} · {row.status}{row.cached ? ' · cached' : ''}{row.id === active ? ' · live' : ''}{row.id === pending ? ' · pending promotion' : ''}</strong>
          <small>{new Date(row.createdAt).toLocaleString()}
            {#if row.startedAt && row.finishedAt}
              · {((Date.parse(row.finishedAt) - Date.parse(row.startedAt)) / 1000).toFixed(2)}s
            {/if}
          </small>
          {#if running(row)}
            <Button label="Cancel build" variant="danger" disabled={busy} onclick={() => act('cancel', row)} />
          {:else}
            {#if row.status === 'succeeded' && origin}{@render preview(row)}{/if}
            <Button label={row.status === 'succeeded' ? 'Rebuild' : 'Retry'} variant="secondary" disabled={busy} onclick={() => act('retry', row)} />
          {/if}
          <Button label={selected === row.id ? 'Hide logs' : 'Logs'} variant="secondary" onclick={() => selected = selected === row.id ? '' : row.id} />
        </div>
        {#if row.error}<p role="alert">{row.error}</p>{/if}
        {#if selected === row.id}<BuildLogs build={row} running={running(row)} />{/if}
      </article>
    {:else}
      <p>No builds yet.</p>
    {/each}
    {#if more}<Button label="Load older builds" variant="secondary" onclick={() => pages++} />{/if}
  </section>
{:else if pending || (current && running(current))}
  <p aria-live="polite">{pending ? 'Promotion pending' : `Build v${version} · ${current?.status}`}</p>
{/if}

<style>
  a { color: var(--accent); font-weight: 550 }
  a:hover { text-decoration: underline }
  section, p { width: 100%; min-width: 0 }
  article { border-top: 1px solid var(--border); margin-top: 12px; padding-top: 12px }
  div { display: flex; gap: 10px; align-items: center; flex-wrap: wrap }
  small { color: var(--muted); margin-right: auto }
  [role=alert] { color: var(--danger); overflow-wrap: anywhere; white-space: pre-wrap }
</style>
