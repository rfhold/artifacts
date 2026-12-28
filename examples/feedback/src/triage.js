// Keep human notes first. The existing store only accepts status, notes and artifactId.
const marker = '\n\n[Feedback triage v1] '
const fraction = n => Number.isFinite(n) && n >= 0 && n <= 1
const text = value => typeof value === 'string'

export function unpack(notes = '') {
  const at = notes.lastIndexOf(marker)
  if (at >= 0) {
    try {
      const { assignee, fix, pins, history } = JSON.parse(notes.slice(at + marker.length))
      if (text(assignee) && text(fix) && Array.isArray(pins) && Array.isArray(history) &&
          pins.every(p => fraction(p?.x) && fraction(p.y) && text(p.label)) &&
          history.every(h => text(h?.time) && text(h.status) && text(h.assignee) && text(h.fix))) {
        return { notes: notes.slice(0, at), assignee, fix, pins, history }
      }
    } catch { /* Keep unrecognized text intact. */ }
  }
  return { notes, assignee: '', fix: '', pins: [], history: [] }
}

export function triagePut(report, edit, undo = false) {
  const { id, artifactId, revision } = report
  const { status, assignee, fix, pins } = edit
  const history = [...report.history, { status, assignee, fix, time: new Date().toISOString(), undo }]
  const notes = edit.notes + marker + JSON.stringify({ assignee, fix, pins, history })
  const put = { key: { collection: 'triage', id }, fieldsJson: JSON.stringify({ artifactId, status, notes }) }
  if (revision) put.expectedRevision = revision
  return put
}

export function attachmentKey({ artifactId, snapshotKey }, storeId) {
  if (!artifactId || !snapshotKey?.startsWith(`${artifactId}/`) ||
      snapshotKey.split('/').some(part => !part || part === '.' || part === '..' || part.includes('\\'))) {
    throw Error('Missing or invalid snapshot key.')
  }
  return { storeId, key: snapshotKey }
}

export function matches(item, query, category, filter) {
  return (!filter || item.status === filter) && (!category || item.category === category) &&
    [item.artifactTitle, item.artifactId, item.title, item.message, item.url, item.route, item.notes,
      item.assignee, item.fix, ...item.pins.map(p => p.label)]
      .join(' ').toLowerCase().includes(query.trim().toLowerCase())
}
