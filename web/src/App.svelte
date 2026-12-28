<script lang="ts">
  import Configuration from './Configuration.svelte'
  import { onMount } from 'svelte'

  type Profile = { id: string; name: string }
  let profile = $state.raw<Profile | null>()
  let failed = $state(false)
  const next = location.pathname.startsWith('//') ? '/' : location.pathname + location.search + location.hash
  let request = 0

  async function check() {
    const attempt = ++request
    try {
      const result = await fetch('/auth/me', { cache: 'no-store' })
      if (!result.ok && result.status !== 401) throw Error()
      const user: Profile | null = result.ok ? await result.json() : null
      if (attempt !== request) return
      if (profile !== undefined && user?.id !== profile?.id) {
        profile = undefined
        queueMicrotask(() => location.reload())
        return
      }
      failed = false
      profile = user
    } catch {
      if (attempt === request) failed = true
    }
  }
  onMount(check)
</script>

<svelte:window onpageshow={event => { if (event.persisted) void check() }}
  onstorage={event => { if (event.key === 'artifacts-logout') void check() }} />
<svelte:document onvisibilitychange={() => { if (!document.hidden) void check() }} />
{#if failed}
  <main><p role="alert">Could not verify your account.</p><button onclick={check}>Try again</button></main>
{/if}
{#if profile}
  <div hidden={failed}><Configuration {profile} refresh={check} /></div>
{:else if profile === null && !failed}
  <main>
    <h1>ARTIFACTS</h1>
    <div class="leader"></div>
    <a href={`/auth/login?next=${encodeURIComponent(next)}`}>Sign in with Authentik</a>
  </main>
{/if}

<style>
  main { width: min(90%, 380px); margin: 20vh auto; display: grid; justify-items: center; gap: 20px; background: var(--surface); border: 1px solid var(--line); border-radius: var(--panel-radius); padding: 36px 18px }
  .leader { width: 96px }
  a, button { padding: 10px 18px; border: none; border-radius: var(--radius); background: var(--accent); color: var(--on-accent); cursor: pointer }
  a { text-decoration: none }
  a:hover, button:hover { background: white }
</style>
