export type Task = { id: string; revision: string; fields: { title: string; completed: boolean } }
export type Trigger = { timezone: string; after?: string; at?: number; cron?: string }
export type Definition = {
  id: string
  server: 'artifacts'
  task?: { storeId: string; collection: 'todos'; id: string }
  trigger: Trigger
  action: { notify: { title: string; url: string; tag: string } }
}
export type Reminder = {
  id: string
  revision: number
  definition: Definition
  status: 'active' | 'paused' | 'finished' | 'cancelled'
  nextAt: number | null
  remainingMs: number | null
  lastOutcome: string
  pauseReason?: string
  deliveryEnabled: boolean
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

export function localTime(ms: number) {
  const d = new Date(ms)
  return new Date(ms - d.getTimezoneOffset() * 60_000).toISOString().slice(0, 16)
}

export function shortcut(minutes: number, now: number) {
  const d = new Date(now)
  if (minutes) return localTime(Math.ceil((now + minutes * 60_000) / 60_000) * 60_000)
  d.setDate(d.getDate() + 1)
  d.setHours(9, 0, 0, 0)
  return localTime(d.getTime())
}

export function taskTrigger(local: string, repeat: string, now: number): Trigger {
  const d = new Date(local)
  if (!Number.isFinite(d.getTime()) || localTime(d.getTime()) !== local) throw Error('Choose a valid local time.')
  if (+d <= now) throw Error('Choose a future time.')
  const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone
  if (repeat === 'once') return { at: +d, timezone }
  const weekday = repeat === 'weekly' ? d.getDay() : '*'
  return { cron: `${d.getMinutes()} ${d.getHours()} * * ${weekday}`, timezone }
}

export function definition(id: string, trigger: Trigger, task?: Definition['task']): Definition {
  const title = task ? 'Todo reminder' : id === 'focus' ? 'Focus session complete' : 'Timer complete'
  const url = task ? taskRoute(task.id) : '/timers'
  return { id, server: 'artifacts', ...(task ? { task } : {}), trigger, action: { notify: { title, url, tag: id } } }
}

export function left(item: Reminder, now: number) {
  const ms = item.nextAt === null ? item.remainingMs ?? 0 : item.nextAt - now
  return Math.max(0, Math.ceil(ms / 1000))
}

export function active(item: Reminder) {
  return item.status === 'active' || item.status === 'paused'
}

export function viewFor(task: Task, reminder: Reminder | undefined, now: number) {
  if (task.fields.completed) return 'Completed'
  const tomorrow = new Date(now)
  tomorrow.setHours(24, 0, 0, 0)
  return reminder?.nextAt && reminder.nextAt >= +tomorrow ? 'Upcoming' : 'Today'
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
