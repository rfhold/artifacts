export default async function (ctx, { title, idempotencyKey }) {
  if (typeof title !== 'string' || !title.trim() || title.length > 200 ||
      typeof idempotencyKey !== 'string' || !/^[a-zA-Z0-9_-]{1,96}$/.test(idempotencyKey)) {
    throw Error('Supply a title and an opaque idempotency key.')
  }
  const tasks = ctx.store('tasks')
  const id = `task-${idempotencyKey}`
  const fields = { title: title.trim(), completed: false }
  try {
    return await tasks.create({ id, fields })
  } catch (error) {
    // Recover a committed create whose response was lost, without overwriting edits.
    const current = await tasks.get(id)
    if (current?.fields.title !== fields.title) throw error
    return current
  }
}
