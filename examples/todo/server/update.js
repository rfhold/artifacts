export default async function (ctx, { id, expectedRevision, title, reopen }) {
  if (typeof id !== 'string' || !id.trim() || typeof expectedRevision !== 'string' || !expectedRevision ||
      title === undefined && reopen !== true || reopen !== undefined && typeof reopen !== 'boolean' ||
      title !== undefined && (typeof title !== 'string' || !title.trim() || title.length > 200)) {
    throw Error('Supply a revision and a title or reopen the task.')
  }
  const tasks = ctx.store('tasks')
  const { revision, fields } = await tasks.get(id)
  if (revision !== expectedRevision) throw Error('Task changed. Review the latest version.')
  return tasks.update({
    id, revision,
    fields: { title: title?.trim() ?? fields.title, completed: reopen ? false : fields.completed },
  })
}
