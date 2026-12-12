import { mcp } from 'shell:bridge'

export function threadRoute(thread) {
  return `${thread.path.split('#')[0]}#comment=${encodeURIComponent(thread.id)}`
}

export function sourceLink(thread) {
  try {
    const url = new URL(thread.origin)
    if (!['http:', 'https:'].includes(url.protocol) || url.origin !== thread.origin) return
    const route = threadRoute(thread)
    if (!/^\/(?!\/)/.test(route) || /[?\\\s]/.test(route)) return
    const target = new URL(route, url)
    if (target.origin !== url.origin) return
    if (/^\/(?:builds|assets|_pwa|manifest\.webmanifest|index\.html)(?:\/|$)/.test(target.pathname) ||
        target.pathname.includes('%25')) return `${url.origin}/#route=${encodeURIComponent(route)}`
    return target.href
  } catch {
    return
  }
}

export function matches(thread, { resourceId, pathPrefix, scope } = {}) {
  return (resourceId == null || thread.resourceId === resourceId) &&
    (pathPrefix == null || thread.path.startsWith(pathPrefix)) &&
    (scope == null || thread.scopes.includes(scope))
}

export function uuid() {
  if (crypto.randomUUID) return crypto.randomUUID()
  const bytes = crypto.getRandomValues(new Uint8Array(16))
  bytes[6] = (bytes[6] & 15) | 64
  bytes[8] = (bytes[8] & 63) | 128
  const hex = Array.from(bytes, b => b.toString(16).padStart(2, '0')).join('')
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
}

export function timestamp(iso) {
  return new Date(iso).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })
}

function decode(row, threads) {
  const fields = JSON.parse(row.fieldsJson)
  if (!fields.authorId) throw Error('Missing author')
  const record = { ...fields, id: row.key.id, revision: row.revision }
  if (row.key.collection === 'threads') {
    const scopes = JSON.parse(fields.scopes)
    if (!Array.isArray(scopes) || !['private', 'shared'].includes(fields.visibility)) throw Error('Invalid thread')
    threads.set(record.id, { ...record, scopes, messages: [] })
  } else {
    const thread = threads.get(fields.threadId)
    if (!thread || thread.artifactId !== fields.artifactId) return
    const author = fields.legacyName ? `${fields.authorId} · Unverified name: ${fields.legacyName}` : fields.authorId
    thread.messages.push({ ...record, author })
    if (fields.at > thread.updated) thread.updated = fields.at
  }
}

export function conversations({ storeId, alias, artifactId }, onChange, onError) {
  const abort = new AbortController()
  const { signal } = abort
  const filters = artifactId == null ? [] : [
    { field: 'artifactId', comparison: 1, valueJson: JSON.stringify(artifactId) },
  ]
  let generation = 0
  let timer

  async function call(name, args) {
    if (!storeId) throw Error('Configure the conversations store.')
    await mcp.ready()
    signal.throwIfAborted()
    const result = await mcp.server(alias).callTool({ name, arguments: { storeId, ...args } }, { signal })
    if (result.isError) throw Error(result.content?.[0]?.text || `${name} failed`)
    return result.structuredContent
  }

  async function refresh() {
    clearTimeout(timer)
    const request = ++generation
    try {
      const rows = new Map()
      let skipped = false
      for (const collection of ['threads', 'comments']) {
        let cursor = ''
        do {
          const page = await call('find_records', { collection, filters, cursor })
          if (request !== generation) return
          for (const row of page.records) {
            try {
              decode(row, rows)
            } catch {
              skipped = true
            }
          }
          cursor = page.nextCursor
        } while (cursor)
      }
      const threads = [...rows.values()].filter(t => t.messages.length)
      for (const t of threads) t.messages.sort((a, b) => a.at.localeCompare(b.at) || a.id.localeCompare(b.id))
      onChange(threads.sort((a, b) => b.updated.localeCompare(a.updated)))
      onError(skipped ? 'Some conversations could not be read.' : '')
    } catch (error) {
      if (request === generation) {
        onChange([])
        onError(String(error))
      }
    } finally {
      if (request === generation) timer = setTimeout(refresh, 8000)
    }
  }

  refresh()
  return {
    refresh,
    async save({ id, revision, scopes, messages, authorId, ...fields }, body) {
      const mutations = []
      const at = new Date().toISOString()
      if (!revision && !body?.trim()) throw Error('A new thread requires a comment.')
      if (!revision || !body || fields.resolved) {
        const put = {
          key: { collection: 'threads', id },
          fieldsJson: JSON.stringify({
            ...fields, scopes: JSON.stringify(scopes), updated: at,
            visibility: fields.visibility ?? 'private', resolved: body ? false : fields.resolved,
          }),
        }
        if (revision) put.expectedRevision = revision
        mutations.push({ put })
      }
      if (body) {
        mutations.push({ put: {
          key: { collection: 'comments', id: `${fields.artifactId}:${uuid()}` },
          fieldsJson: JSON.stringify({
            threadId: id, artifactId: fields.artifactId, body: body.trim(), legacyName: '', at,
          }),
        } })
      }
      await call('write_batch', { mutations })
      if (!signal.aborted) await refresh()
    },
    destroy() {
      generation++
      clearTimeout(timer)
      abort.abort()
    },
  }
}
