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

export function message(name, body) {
  return { author: name.trim() || 'Guest', body: body.trim(), at: new Date().toISOString() }
}

export function timestamp(iso) {
  return new Date(iso).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })
}

function decode(row) {
  const fields = JSON.parse(row.fieldsJson)
  const messages = JSON.parse(fields.messages)
  const scopes = JSON.parse(fields.scopes)
  if (!Array.isArray(scopes) || !Array.isArray(messages) || !messages.length ||
      !messages.every(m => typeof m?.body === 'string' && typeof m.author === 'string' && typeof m.at === 'string')) {
    throw Error('Invalid conversation')
  }
  return { ...fields, messages, scopes, id: row.key.id, revision: row.revision }
}

export function conversations({ storeId, alias, artifactId }, onChange, onError) {
  const abort = new AbortController()
  const { signal } = abort
  const collection = 'threads'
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
      let cursor = ''
      let skipped = false
      do {
        const page = await call('find_records', { collection, filters, cursor })
        if (request !== generation) return
        for (const row of page.records) {
          try {
            rows.set(row.key.id, decode(row))
          } catch {
            skipped = true
          }
        }
        cursor = page.nextCursor
      } while (cursor)
      onChange([...rows.values()].sort((a, b) => b.updated.localeCompare(a.updated)))
      onError(skipped ? 'Some conversations could not be read.' : '')
    } catch (error) {
      if (request === generation) onError(String(error))
    } finally {
      if (request === generation) timer = setTimeout(refresh, 8000)
    }
  }

  refresh()
  return {
    refresh,
    async save({ id, revision, scopes, messages, ...fields }) {
      const put = {
        key: { collection, id },
        fieldsJson: JSON.stringify({
          ...fields, scopes: JSON.stringify(scopes), messages: JSON.stringify(messages),
          updated: new Date().toISOString(),
        }),
      }
      if (revision) put.expectedRevision = revision
      try {
        const result = await call('write_batch', { mutations: [{ put }] })
        return decode(result.written[0])
      } finally {
        if (!signal.aborted) refresh()
      }
    },
    destroy() {
      generation++
      clearTimeout(timer)
      abort.abort()
    },
  }
}
