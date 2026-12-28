export default async function (ctx, { query = '', cursor = '' }) {
  const needle = query.trim().toLowerCase()
  const { objects, nextCursor } = await ctx.store('documents').listObjects({ cursor })
  const documents = objects.filter(({ key }) => key.key.toLowerCase().includes(needle))
    .map(({ key, revision, contentType, size }) => ({ key: key.key, revision, contentType, size }))
  return { documents, nextCursor: nextCursor || '' }
}
