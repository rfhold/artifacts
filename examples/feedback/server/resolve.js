// The guest runs standalone. Keep the notes format compatible with src/triage.js.
const marker = '\n\n[Feedback triage v1] '

function resolveNotes(notes, fix, time) {
  const at = notes.lastIndexOf(marker)
  const meta = at < 0 ? { assignee: '', history: [], pins: [] } : JSON.parse(notes.slice(at + marker.length))
  const text = value => typeof value === 'string'
  const fraction = n => Number.isFinite(n) && n >= 0 && n <= 1
  if (!text(meta.assignee) || !Array.isArray(meta.history) || !Array.isArray(meta.pins) ||
      !meta.history.every(h => text(h?.time) && text(h.status) && text(h.assignee) && text(h.fix)) ||
      !meta.pins.every(p => fraction(p?.x) && fraction(p.y) && text(p.label)) ||
      (at >= 0 && !text(meta.fix))) {
    throw Error('Review these notes in Feedback.')
  }
  meta.fix = fix
  meta.history.push({ status: 'Resolved', assignee: meta.assignee, fix, time, undo: false })
  return (at < 0 ? notes : notes.slice(0, at)) + marker + JSON.stringify(meta)
}

export default async function (ctx, {
  id, artifactId, expectedRevision, fixVersion, resolvedAt, reportCursor = '', triageCursor = '',
}) {
  if (!artifactId || !id.startsWith(`${artifactId}:`) || !expectedRevision ||
      !Number.isSafeInteger(fixVersion) || fixVersion < 1 ||
      !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d{3})?Z$/.test(resolvedAt)) throw Error('Invalid resolution.')
  // The runtime clock is fixed. Record the caller's explicit UTC timestamp.
  const time = new Date(resolvedAt).toISOString()
  if (time !== resolvedAt && time.replace('.000Z', 'Z') !== resolvedAt) throw Error('Invalid resolution time.')
  const { records } = await ctx.store('reports').find({ cursor: reportCursor })
  const report = records.find(row => row.id === id && row.fields.artifactId === artifactId)
  if (!report || fixVersion < report.fields.version) throw Error('Check the report and app version.')

  const triage = ctx.store('triage')
  const page = await triage.find({ cursor: triageCursor })
  const review = page.records.find(row => row.id === id && row.fields.artifactId === artifactId)
  if (!review || review.revision !== expectedRevision) throw Error('Review the latest triage revision.')
  if (review.fields.status === 'Resolved') throw Error('Report already resolved.')
  const notes = resolveNotes(review.fields.notes, String(fixVersion), time)
  const fields = { artifactId, status: 'Resolved', notes }
  const saved = await triage.update({ id, revision: expectedRevision, fields })
  return { id, artifactId, status: saved.fields.status, fixVersion, revision: saved.revision }
}
