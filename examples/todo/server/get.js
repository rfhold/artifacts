export default async function (ctx, { id }) {
  if (typeof id !== 'string' || !id.trim()) throw Error('Supply a task ID.')
  return ctx.store('tasks').get(id)
}
