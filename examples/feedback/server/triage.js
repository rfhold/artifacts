export default async function (ctx, { id, cursor = '' }) {
  const { records, nextCursor } = await ctx.store('triage').find({ cursor })
  const row = records.find(record => record.id === id)
  if (!row) return { triage: null, nextCursor: nextCursor || '' }
  const { artifactId, status, notes } = row.fields
  return { triage: { id, artifactId, status, notes, revision: row.revision, triageCursor: cursor }, nextCursor: '' }
}
