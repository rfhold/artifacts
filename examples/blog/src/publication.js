export const postPath = id => `/posts/${encodeURIComponent(id)}`

export function selectedPost(route) {
  const id = route.match(/^\/posts\/([^/#?]+)/)?.[1]
  try { return id ? decodeURIComponent(id) : '' } catch { return '' }
}

export function cover(id) {
  let seed = 0
  for (const char of id) seed = (seed * 31 + char.codePointAt(0)) >>> 0
  return { angle: 15 + seed % 150, hue: seed % 360, x: 20 + seed % 61 }
}

export function monthDays(year, month) {
  const start = new Date(Date.UTC(year, month, 1))
  const count = new Date(Date.UTC(year, month + 1, 0)).getUTCDate()
  return Array.from({ length: count }, (_, i) => ({
    date: new Date(Date.UTC(year, month, i + 1)).toISOString().slice(0, 10),
    column: (start.getUTCDay() + i) % 7 + 1
  }))
}

// Reject invalid dates and gaps in the local clock during a DST change.
export function releaseInstant(value, utc) {
  if (!/^\d{4}-\d\d-\d\dT\d\d:\d\d$/.test(value)) return
  const time = new Date(value + (utc ? 'Z' : ''))
  if (!Number.isFinite(+time)) return
  const wall = new Date(+time - (utc ? 0 : time.getTimezoneOffset() * 60000))
  if (wall.toISOString().slice(0, 16) === value) return time.toISOString()
}

export function mutation(draft, remove) {
  const key = { collection: 'posts', id: draft.id }
  const target = draft.revision ? { key, expectedRevision: draft.revision } : { key }
  if (remove) {
    if (!draft.revision) throw Error('A revision is required to delete a post.')
    return { delete: target }
  }
  return { put: { ...target, fieldsJson: JSON.stringify({ title: draft.title.trim(), body: draft.body }) } }
}
