export async function mapLimit(jobs, limit, signal) {
  const results = []
  let next = 0
  async function run() {
    while (next < jobs.length && !signal.aborted) {
      const index = next++
      try {
        results[index] = { status: 'fulfilled', value: await jobs[index]() }
      } catch (reason) {
        results[index] = { status: 'rejected', reason }
      }
    }
  }
  await Promise.all(Array.from({ length: Math.min(jobs.length, limit) }, run))
  return results
}

export function cursorPage(page, scope) {
  return page?.scope === scope ? page.cursor : undefined
}

export function tiles(rows, offset, size = 48) {
  const start = Math.min(offset, Math.max(0, Math.floor((rows.length - 1) / size) * size))
  return { start, items: rows.slice(start, start + size), more: rows.length > start + size }
}

export function orderedClusters(clusters, field, direction) {
  const value = cluster => {
    if (field === 'name') return cluster.name
    const metric = (cluster.metrics?.data ?? cluster.metrics)?.[field]
    const n = metric?.value ?? metric
    return Number.isFinite(n) ? n : null
  }
  return [...clusters].sort((a, b) => {
    const left = value(a)
    const right = value(b)
    const rank = a.name.localeCompare(b.name)
    if (left == null || right == null) return left === right ? rank : left == null ? 1 : -1
    return (field === 'name' ? rank : left - right) * direction || rank
  })
}
