import { read, title } from './smarthome.js'

const root = 'smarthome://todo'
const owner = 'home_assistant'
const encoder = new TextEncoder()
const validText = (text, limit) => typeof text === 'string' && Boolean(text.trim()) &&
  !/\p{Cc}/u.test(text) && encoder.encode(text).length <= limit
export const validSummary = text => validText(text, 256) && !/[\u2028\u2029]/u.test(text)
const validTarget = row => typeof row?.entity_id === 'string' && /^todo\.[a-z0-9_]+$/.test(row.entity_id) &&
  row.uri === `${root}/${row.entity_id}`

export async function taskLists(server, signal) {
  const data = await read(server, root, signal)
  if (data.owner !== owner || !Array.isArray(data.lists)) throw Error('Invalid task catalog')
  const seen = new Set()
  return data.lists.map(row => {
    if (!validTarget(row) || seen.has(row.entity_id)) throw Error('Invalid task list')
    seen.add(row.entity_id)
    return {
      entity_id: row.entity_id, uri: row.uri, available: row.availability === 'available',
      name: row.friendly_name || title(row.entity_id.slice(5)), actions: row.actions,
    }
  })
}

export async function taskList(server, target, signal) {
  if (!validTarget(target) || !target.available) throw Error('Unavailable list')
  const data = await read(server, target.uri, signal)
  if (data.owner !== owner || data.entity_id !== target.entity_id ||
      typeof data.revision !== 'string' || !/^[\w-]{43}$/.test(data.revision) ||
      !Array.isArray(data.items) || data.items.length > 256) throw Error('Invalid list')
  const ids = new Set()
  for (const item of data.items) {
    if (!validText(item?.uid, 256) || ids.has(item.uid) || !validText(item.summary, 1024) ||
      !['needs_action', 'completed'].includes(item.status)) throw Error('Invalid task')
    ids.add(item.uid)
  }
  const allowed = action => Boolean(target.actions?.[action] && data.actions?.[action])
  return {
    target, items: data.items, revision: data.revision,
    canAdd: allowed('todo.add_item') && data.items.length < 256,
    canComplete: allowed('todo.complete_item'),
  }
}

export function canComplete(list, uid) {
  return list.canComplete && list.items.some(item => item.uid === uid && item.status === 'needs_action') &&
    !list.items.some(item => item.summary === uid)
}

function observed(before, after, change) {
  if (!after || before.revision === after.revision) return false
  if (change.uid !== undefined) {
    return after.items.some(item => item.uid === change.uid && item.status === 'completed')
  }
  const previous = new Set(before.items.map(item => item.uid))
  return after.items.some(item => item.summary === change.summary && !previous.has(item.uid))
}

export async function changeTask(server, list, tools, change, signal, onDispatch) {
  const add = change.uid === undefined
  const name = add ? 'todo_add_item' : 'todo_complete_item'
  const permitted = value => tools.includes(name) && (add ? value.canAdd && validSummary(change.summary)
    : canComplete(value, change.uid))
  if (!permitted(list)) return { status: 'changed', list: null }
  const load = () => taskList(server, list.target, signal).catch(() => null)
  const current = await load()
  if (signal.aborted || current?.revision !== list.revision || !permitted(current)) {
    return { status: 'changed', list: current }
  }
  const input = { entity_id: list.target.entity_id, expected_revision: list.revision,
    ...(add ? { summary: change.summary } : { uid: change.uid }) }
  onDispatch()
  let status = 'unknown'
  try {
    const result = await server.callTool({ name, arguments: input },
      { signal: AbortSignal.any([signal, AbortSignal.timeout(22000)]) })
    const ack = result.structuredContent
    if (result.isError && ['not_allowed', 'revision_conflict'].includes(ack?.error?.code)) status = 'changed'
    else if (!result.isError && ack?.owner === owner && ack.acknowledged === true &&
      ack.entity_id === input.entity_id && ack.action === name.replace('_', '.')) status = 'pending'
  } catch { /* A missing response cannot rule out a completed write. */ }
  const latest = signal.aborted ? null : await load()
  if (status === 'pending' && observed(list, latest, change)) status = 'observed'
  return { status, list: latest }
}
