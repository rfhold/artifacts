export default async function (ctx, { query = '', artifactId, cursor = '' }) {
  const needle = query.trim().toLowerCase()
  const { records, nextCursor } = await ctx.store('reports').find({ cursor })
  const reports = []
  for (const { id, fields } of records) {
    if (artifactId && artifactId !== fields.artifactId) continue
    const { artifactTitle, version, category, message, timestamp, title } = fields
    if (![id, fields.artifactId, artifactTitle, category, message, title]
      .some(value => value.toLowerCase().includes(needle))) continue
    reports.push({
      id, artifactId: fields.artifactId, artifactTitle, version, category, message,
      timestamp, title, hasSnapshot: !!fields.snapshotKey, reportCursor: cursor,
    })
  }
  return { reports, nextCursor: nextCursor || '' }
}
