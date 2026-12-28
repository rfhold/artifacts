<script lang="ts">
  import { timestampMs } from '@bufbuild/protobuf/wkt'
  import type { LaunchArtifactResponse } from '../gen/artifacts/v1/artifact_pb'
  import { attachBridge } from './bridge'
  import { artifacts } from './persistence'
  import { Button } from './ui'

  let { id, versionId, navigate, dirty = $bindable(false), onRoute }: {
    dirty: boolean
    onRoute: () => void
    id: string
    versionId?: string
    navigate: (url: string) => void
  } = $props()

  let launch = $state.raw<LaunchArtifactResponse>()
  let error = $state('')
  let attempt = $state(0)
  let close = () => {}

  $effect(() => {
    attempt
    error = ''
    launch = undefined
    let disposed = false
    let timer: number
    let active: LaunchArtifactResponse | undefined
    const release = (launchId: string) => artifacts.closeLaunch({ launchId }).catch(() => {})
    function stop(message = 'Launch closed.') {
      if (disposed) return
      disposed = true
      dirty = false
      window.clearTimeout(timer)
      if (active) void release(active.launchId)
      launch = undefined
      error = message
    }
    close = () => stop()
    artifacts.launchArtifact({ id, versionId }).then(result => {
      if (disposed) return release(result.launchId)
      active = result
      const url = new URL(result.iframeUrl)
      if (!['http:', 'https:'].includes(url.protocol) || url.origin === location.origin ||
          url.username || url.password || !result.expiresAt) {
        return stop('Invalid artifact launch.')
      }
      const remaining = timestampMs(result.expiresAt) - Date.now()
      const expire = () => stop('Launch expired.')
      if (remaining <= 0) return expire()
      timer = window.setTimeout(expire, remaining)
      launch = result
    }).catch(reason => stop(reason instanceof Error ? reason.message : 'Could not launch artifact.'))
    return () => stop()
  })

  function connect(frame: HTMLIFrameElement, session: LaunchArtifactResponse) {
    const detach = attachBridge(frame, session, close, value => dirty = value, onRoute)
    const initial = document.title
    function title(event: MessageEvent) {
      if (event.source !== frame.contentWindow || event.origin !== 'null' ||
          event.data?.type !== 'artifact.title' || typeof event.data.title !== 'string') return
      document.title = event.data.title.trim().slice(0, 512) || initial
    }
    window.addEventListener('message', title)
    return { destroy() {
      window.removeEventListener('message', title)
      document.title = initial
      detach()
    } }
  }

  function initialUrl(src: string) {
    const url = new URL(src)
    const version = new URLSearchParams(location.search).get('version')
    const query = version === null ? '' : `?${new URLSearchParams({ version })}`
    url.hash = `launch=${encodeURIComponent(location.pathname + query + location.hash)}`
    return url.href
  }
</script>

<svelte:window onpagehide={() => close()} onbeforeunload={event => { if (dirty) event.preventDefault() }} />

<section>
  <header>
    <Button label="Back to artifact" variant="secondary" onclick={() => navigate(`/artifacts/${id}`)} />
    {#if launch}
      <span>Build {launch.buildId}</span>
      <Button label="Close" variant="secondary" onclick={() => { if (!dirty || confirm('Discard unsaved changes?')) close() }} />
    {/if}
  </header>
  {#if launch}
    {#key launch.launchId}
      <iframe title="Launched artifact" sandbox="allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox"
        referrerpolicy="origin" src={initialUrl(launch.iframeUrl)} use:connect={launch}></iframe>
    {/key}
  {:else if error}
    {@const consent = /CONSENT_REQUIRED:([a-f0-9-]{36})/.exec(error)}
    <div>
      {#if consent}
        <p><a target="_blank" rel="noopener" href={`/consent?build=${consent[1]}`}>Review access</a> before launching this version.</p>
      {:else}<p role="alert">{error}</p>{/if}
      <Button label="Relaunch" onclick={() => attempt++} />
    </div>
  {:else}
    <div role="status">Launching artifact…</div>
  {/if}
</section>

<style>
  section { display: flex; flex-direction: column; height: 100dvh }
  header { display: flex; align-items: center; gap: 12px; padding: 10px 16px; background: var(--surface); border-bottom: 1px solid var(--border) }
  span { margin-left: auto; color: var(--system); font: 13px var(--mono); overflow: hidden; text-overflow: ellipsis; white-space: nowrap }
  div { margin: auto; display: grid; gap: 16px; justify-items: center; width: min(92%, 460px); overflow-wrap: anywhere; padding: 24px; background: var(--surface); border: 1px solid var(--line); border-radius: var(--panel-radius) }
  @media (max-width: 540px) {
    header { flex-wrap: wrap; justify-content: space-between; gap: 6px }
    span { order: 3; width: 100% }
  }
  iframe { flex: 1; width: 100%; border: 0 }
</style>
