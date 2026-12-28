export default async function (ctx, { id, reportCursor = '' }) {
  const { records } = await ctx.store('reports').find({ cursor: reportCursor })
  const report = records.find(row => row.id === id)
  if (!report) throw Error('Report unavailable. Repeat the search.')
  const { artifactId, snapshotKey: key } = report.fields
  if (!/^[a-zA-Z0-9_-]+$/.test(artifactId) || !id.startsWith(`${artifactId}:`) ||
      !key.startsWith(`${artifactId}/`) || !/^[a-zA-Z0-9_-]+\.html$/.test(key.slice(artifactId.length + 1))) {
    throw Error('Invalid snapshot reference.')
  }
  const { object, data } = await ctx.store('snapshots').readObject({ key })
  if (object.key.key !== key || !/^text\/html(;|$)/i.test(object.contentType) || !data) {
    throw Error('Snapshot unavailable.')
  }
  return { id, revision: object.revision, contentType: object.contentType, encoding: 'base64', data }
}
