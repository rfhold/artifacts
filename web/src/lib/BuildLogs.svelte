<script lang="ts">
  import { builds } from './persistence'
  import type { Build, BuildLog } from '../gen/artifacts/v1/build_pb'

  let { build, running }: { build: Build; running: boolean } = $props()
  let logs = $state.raw<BuildLog[]>([])
  let error = $state('')
  let buildId = $derived(build.id)

  $effect(() => {
    const id = buildId
    const poll = running
    let stopped = false
    let timer: ReturnType<typeof setTimeout>
    async function read() {
      try {
        const page = await builds.getBuildLogs({ id, after: logs.at(-1)?.seq ?? 0n })
        if (stopped) return
        if (page.logs.length) logs = [...logs, ...page.logs]
        error = ''
        if (page.more || poll) timer = setTimeout(read, page.more ? 0 : 1000)
      } catch (e) {
        if (stopped) return
        error = e instanceof Error ? e.message : 'Could not load logs.'
        if (poll) timer = setTimeout(read, 3000)
      }
    }
    void Promise.resolve().then(read)
    return () => { stopped = true; clearTimeout(timer) }
  })
</script>

<small>{build.shellId} · Attempt {build.attempt} · {build.id}</small>
{#if error}<p role="alert">{error}</p>{/if}
<pre>{#each logs as log (log.seq)}<span class:stderr={log.stream === 'stderr'}>[{log.attempt} · {log.stream}] {log.content}{log.content.endsWith('\n') ? '' : '\n'}</span>{:else}{running ? 'Waiting for logs…' : 'No logs.'}{/each}</pre>

<style>
  pre { background: var(--canvas); padding: 12px; border-radius: var(--radius); max-height: 320px; overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere }
  small { color: var(--muted); overflow-wrap: anywhere }
  .stderr, [role=alert] { color: var(--danger) }
</style>
