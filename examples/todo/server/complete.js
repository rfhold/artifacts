export default async function (ctx, { id, expectedRevision }) {
  if (typeof id !== 'string' || !id.trim() || typeof expectedRevision !== 'string' || !expectedRevision) {
    throw Error('Supply a task ID and revision.')
  }
  const tasks = ctx.store('tasks')
  const task = await tasks.get(id)
  if (task.revision !== expectedRevision) throw Error('Task changed. Review the latest version.')
  if (task.fields.completed) return task
  const saved = await tasks.update({
    id, revision: expectedRevision, fields: { title: task.fields.title, completed: true },
  })
  await ctx.events.emit('task.completed', { taskId: id })
  return saved
}
