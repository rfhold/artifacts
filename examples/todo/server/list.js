export default async function (ctx, { cursor, completed } = {}) {
  if (cursor !== undefined && typeof cursor !== 'string' ||
      completed !== undefined && typeof completed !== 'boolean') throw Error('Invalid task filter.')
  const { records, nextCursor } = await ctx.store('tasks').find(cursor ? { cursor } : {})
  return {
    records: completed === undefined ? records : records.filter(task => task.fields.completed === completed),
    nextCursor: nextCursor || '',
  }
}
