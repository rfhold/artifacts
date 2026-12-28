export type Task = { id: string; revision: string; fields: { title: string; completed: boolean } }
export type Reminder = {
  id: string
  revision: number
  definition: { id: string; task?: { storeId: string; collection: string; id: string }; trigger: { timezone: string; at?: number; cron?: string } }
  status: 'active' | 'paused' | 'finished' | 'cancelled'
  nextAt: number | null
}

export function taskRoute(id: string) {
  return `/todos/${encodeURIComponent(id)}`
}

export async function reminderId(storeId: string, taskId: string) {
  // The same person's devices must contend on one intent, even before the first refresh.
  const bytes = new TextEncoder().encode(JSON.stringify([storeId, taskId]))
  const digest = await crypto.subtle.digest('SHA-256', bytes)
  return `reminder-${Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('')}`
}

export function routeTarget(route: string) {
  const id = route.match(/^\/todos\/([^/#?]+)\/?(?:[#?]|$)/)?.[1]
  try { return id && decodeURIComponent(id) } catch { return undefined }
}

export function definition(id: string, storeId: string, task: { id: string; title: string; at: number; every?: string }) {
  const d = new Date(task.at)
  const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone
  const cron = `${d.getMinutes()} ${d.getHours()} * * ${task.every === 'weekly' ? d.getDay() : '*'}`
  return {
    id, server: 'artifacts',
    task: { storeId, collection: 'todos', id: task.id },
    trigger: task.every ? { cron, timezone } : { at: task.at, timezone },
    action: { notify: { title: [...task.title].slice(0, 60).join(''), url: taskRoute(task.id), tag: id } },
  }
}

export function due(item?: Reminder) {
  if (item?.status !== 'active' || !item.nextAt) return { at: null, every: undefined }
  const { cron } = item.definition.trigger
  return { at: item.nextAt, every: cron && (cron.endsWith('*') ? 'daily' : 'weekly') }
}

export async function allTasks(call: (name: string, args: object) => Promise<{ records: Task[]; nextCursor: string }>) {
  const rows = new Map<string, Task>()
  const seen = new Set<string>()
  let cursor = ''
  do {
    if (seen.has(cursor)) throw Error('The task list changed. Refresh to try again.')
    seen.add(cursor)
    const page = await call('list_tasks', cursor ? { cursor } : {})
    for (const row of page.records) rows.set(row.id, row)
    cursor = page.nextCursor
  } while (cursor)
  return [...rows.values()]
}
