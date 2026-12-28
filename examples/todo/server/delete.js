export default async function (ctx, { id, expectedRevision }) {
  if (typeof id !== 'string' || !id.trim() || typeof expectedRevision !== 'string' || !expectedRevision) {
    throw Error('Supply a task ID and revision.')
  }
  return ctx.store('tasks').delete({ id, revision: expectedRevision })
}
