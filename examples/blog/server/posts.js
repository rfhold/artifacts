export default async function (ctx, { query = '', id, cursor = '' }) {
  const needle = query.trim().toLowerCase()
  const posts = ctx.store('posts')
  for (let page = 0; page < 8; page++) {
    const result = await posts.find({ cursor, limit: 8 })
    const matches = []
    for (const row of result.records) {
      // Only the published title/body schema belongs in this endpoint.
      const { title, body } = row.fields
      if (typeof title !== 'string' || typeof body !== 'string' || Object.keys(row.fields).length !== 2) continue
      const summary = { id: row.id, revision: row.revision, title, path: `/posts/${encodeURIComponent(row.id)}` }
      if (row.id === id) return { post: { ...summary, body }, nextCursor: '' }
      if (!id && (title.toLowerCase().includes(needle) || body.toLowerCase().includes(needle))) {
        matches.push(summary)
      }
    }
    cursor = result.nextCursor || ''
    if (!id) return { posts: matches, nextCursor: cursor }
    if (!cursor) break
  }
  return { post: null, nextCursor: cursor }
}
