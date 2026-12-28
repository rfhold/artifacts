type Notification = { method: string; params: { cursor?: string; truncated?: boolean; reason?: string } }
type Server = {
  readResource(params: { uri: string }, options: { signal: AbortSignal }): Promise<unknown>
  streamEvents(params: Record<string, unknown>, options: { signal: AbortSignal }): ReadableStream<Notification>
}
type Options<T> = {
  server: string
  uri: string
  refreshOn?: { event: string; arguments?: Record<string, unknown> }
  select?: (response: unknown) => T
  observedAt?: (response: unknown) => number
  staleMs?: number
  pollMs?: number
  signal?: AbortSignal
}
type Snapshot<T> = {
  value: T | undefined
  observedAt: number | undefined
  connection: 'idle' | 'connecting' | 'live' | 'snapshot' | 'retrying' | 'closed'
  freshness: 'unknown' | 'fresh' | 'stale'
  pending: number
  refreshing: boolean
  error: unknown
}

const denied = (error: unknown) =>
  /denied|revoked|forbidden|unauthori[sz]ed|unbound|permission|access|launch closed|launch_expired|session or build changed|disconnected|401|403/i.test(String(error))

function empty<T>(connection: Snapshot<T>['connection']): Snapshot<T> {
  return { value: undefined, observedAt: undefined, connection, freshness: 'unknown',
    pending: 0, refreshing: false, error: undefined }
}

export function createLive(mcp: { server(alias: string): Server }) {
  function resource<T = unknown>(options: Options<T>) {
    const { server, uri, refreshOn, staleMs = 60_000, pollMs, signal } = options
    if (!Number.isFinite(staleMs) || staleMs < 0 || staleMs > 2_147_483_647 ||
      pollMs != null && (!Number.isFinite(pollMs) || pollMs < 0 || pollMs > 2_147_483_647)) {
      throw RangeError('Invalid resource interval')
    }
    const listeners = new Set<(snapshot: Snapshot<T>) => void>()
    let state = empty<T>('idle')
    let session: AbortController | undefined
    let stale: ReturnType<typeof setTimeout>, retry: ReturnType<typeof setTimeout>
    let batch: ReturnType<typeof setTimeout>, poll: ReturnType<typeof setInterval>
    let dirty = false, cursor: string | undefined, failures = 0
    let receivedAt: number | undefined

    function publish(next: Partial<Snapshot<T>>) {
      state = { ...state, ...next }
      for (const listener of listeners) listener(state)
    }

    function stop(closed: boolean, error?: unknown) {
      session?.abort()
      session = undefined
      clearTimeout(stale)
      clearTimeout(retry)
      clearTimeout(batch)
      clearInterval(poll)
      signal?.removeEventListener('abort', dispose)
      cursor = undefined
      receivedAt = undefined
      failures = 0
      dirty = false
      publish({ ...empty<T>(closed ? 'closed' : 'idle'), error })
      listeners.clear()
    }
    function dispose() { stop(true) }

    function schedule() {
      if (!session || dirty) return
      dirty = true
      receivedAt = undefined
      clearTimeout(stale)
      if (state.freshness === 'fresh') publish({ freshness: 'stale' })
      batch = setTimeout(refresh, 32)
    }

    async function refresh() {
      const current = session
      if (!current || state.connection === 'connecting' || state.connection === 'retrying') return
      if (state.refreshing) return
      dirty = false
      clearTimeout(batch)
      publish({ refreshing: true })
      try {
        const raw = await mcp.server(server).readResource({ uri }, { signal: current.signal })
        if (current !== session || !['live', 'snapshot'].includes(state.connection)) return
        const value = options.select ? options.select(raw) : raw as T
        // The host can return the same cached read for five seconds.
        const now = Date.now()
        if (receivedAt == null || now - receivedAt >= 5000) receivedAt = now
        const observedAt = options.observedAt ? options.observedAt(raw) : receivedAt
        if (!Number.isFinite(observedAt)) throw RangeError('Invalid observation time')
        const remaining = Math.min(now, observedAt) + staleMs - now
        clearTimeout(stale)
        if (remaining > 0) stale = setTimeout(() => publish({ freshness: 'stale' }), remaining)
        publish({ value, observedAt, freshness: !dirty && remaining > 0 ? 'fresh' : 'stale', error: undefined })
      } catch (error) {
        if (current !== session) return
        if (denied(error)) return stop(true, error)
        clearTimeout(stale)
        receivedAt = undefined
        publish({ error, value: undefined, observedAt: undefined, freshness: 'unknown' })
      } finally {
        if (current === session) {
          publish({ refreshing: false })
          if (dirty) {
            dirty = false
            schedule()
          }
        }
      }
    }

    async function watch(current: AbortController) {
      if (current !== session || !refreshOn) return
      publish({ connection: 'connecting' })
      try {
        const stream = mcp.server(server).streamEvents({
          name: refreshOn.event, arguments: refreshOn.arguments, cursor,
        }, { signal: current.signal })
        for await (const { method, params } of stream) {
          if (current !== session) return
          if (params.cursor != null) cursor = params.cursor
          if (method === 'notifications/events/terminated') {
            cursor = undefined
            throw Error(params.reason || 'Event stream terminated')
          }
          if (method === 'notifications/events/heartbeat' && !params.truncated) {
            failures = 0
            if (state.error) schedule()
            continue
          }
          if (method !== 'notifications/events/active' && method !== 'notifications/events/event' && !params.truncated) continue
          if (state.connection !== 'live') {
            publish({ connection: 'live' })
            dirty = false
          }
          if (method === 'notifications/events/event') failures = 0
          schedule()
        }
        throw Error('Event stream ended')
      } catch (error) {
        if (current !== session) return
        if (denied(error)) return stop(true, error)
        clearTimeout(stale)
        clearTimeout(batch)
        dirty = true
        publish({ error, connection: 'retrying', freshness: 'unknown', observedAt: undefined, value: undefined })
        retry = setTimeout(() => watch(current), Math.min(30_000, 500 * 2 ** failures++))
      }
    }

    function subscribe(listener: (snapshot: Snapshot<T>) => void) {
      if (signal?.aborted && state.connection !== 'closed') dispose()
      listener(state)
      if (state.connection === 'closed') return () => {}
      listeners.add(listener)
      if (!session) {
        session = new AbortController()
        signal?.addEventListener('abort', dispose, { once: true })
        if (pollMs) poll = setInterval(refresh, Math.max(5_000, pollMs))
        if (refreshOn) void watch(session)
        else {
          publish({ connection: 'snapshot' })
          void refresh()
        }
      }
      return () => {
        if (listeners.delete(listener) && !listeners.size) stop(false)
      }
    }

    async function action<R>(run: () => Promise<R>) {
      const current = session
      if (!current) throw Error('Subscribe before issuing actions')
      publish({ pending: state.pending + 1 })
      try {
        return await run()
      } catch (error) {
        if (current === session && denied(error)) stop(true, error)
        throw error
      } finally {
        if (current === session) {
          publish({ pending: state.pending - 1 })
          schedule()
        }
      }
    }
    return { subscribe, refresh, action, dispose, current: () => state }
  }
  return { resource }
}
