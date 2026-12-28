import { For, Show, createEffect, createMemo, createSignal, onCleanup, onMount } from 'solid-js'
import { createFeedback } from 'artifact:feedback'
import { disconnect, mcp, notifications, standalone } from 'shell:bridge'
import { config } from 'shell:config'
import { navigation } from 'shell:navigation'
import { Segmented } from 'shell:controls'
import 'shell:dot'
import { active, allTasks, routeTarget, shortcut, taskRoute, viewFor } from './model'
import type { Reminder, Task } from './model'
import { createReminders, ReminderCard, ReminderEditor, Timers } from './reminders'
import './style.css'

function Preferences(props: { storeId: string }) {
  const id = 'new-todos'
  const [enabled, setEnabled] = createSignal(false)
  const [showsTitles, setShowsTitles] = createSignal(false)
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal('')

  async function update(action: () => Promise<void>) {
    setBusy(true)
    setError('')
    try {
      await action()
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(false)
    }
  }

  onMount(() => void update(async () => {
    const rules = await notifications.listSubscriptions()
    const rule = rules.find(rule => rule.id === id)
    setEnabled(!!rule)
    setShowsTitles(!!rule?.notification?.body)
  }))

  async function toggle() {
    if (enabled()) {
      await notifications.unsubscribe(id)
      setEnabled(false)
      setShowsTitles(false)
      return
    }
    await subscribe()
  }

  async function subscribe() {
    if (await notifications.requestPermission() !== 'granted') {
      throw Error('Allow notifications in your browser settings, then try again.')
    }
    await notifications.subscribe({
      id, server: 'artifacts',
      event: { name: 'record.created', arguments: { storeId: props.storeId, collection: 'todos' } },
      notification: { title: 'New todo', url: '/todos/{{recordId}}', tag: 'todo-{{recordId}}' },
    })
    setEnabled(true)
    setShowsTitles(false)
  }

  return <footer class="dot-row">
    <button disabled={busy()} onClick={() => update(toggle)}>
      {enabled() ? 'Turn off new task notifications' : 'Notify me about new tasks'}
    </button>
    <Show when={showsTitles()}>
      <small>Your current notifications can show task titles on the lock screen.</small>
      <button disabled={busy()} onClick={() => update(subscribe)}>Hide titles on this device</button>
    </Show>
    <button class="danger" disabled={busy()} onClick={() => update(async () => {
      await disconnect()
      location.replace('/')
    })}>Disconnect device</button>
    <Show when={error()}><p role="alert">{error()}</p></Show>
  </footer>
}

const views = ['Today', 'Upcoming', 'Timers', 'Completed'].map(label => ({ label, value: label }))
const routes = { '/': 'Today', '/upcoming': 'Upcoming', '/timers': 'Timers', '/completed': 'Completed' }

export default function App() {
  const feedback = createFeedback()
  const storeId = config.storeId
  const paired = standalone()
  const schedule = createReminders(paired)
  const [now, setNow] = createSignal(Date.now())
  const [tasks, setTasks] = createSignal<Task[]>([])
  const [route, setRoute] = createSignal(navigation.current())
  const [draft, setDraft] = createSignal('')
  const [editing, edit] = createSignal<Task>()
  const [deleting, remove] = createSignal<Task>()
  const [plan, setPlan] = createSignal<{ task: Task; initial: string; prior?: Reminder }>()
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal('')
  const [connectionError, setConnectionError] = createSignal('')
  const [status, setStatus] = createSignal('Connecting')
  let key = crypto.randomUUID()
  let controller = new AbortController()
  let reading: Promise<void> | undefined
  let refreshAgain = false
  let listRoot!: HTMLUListElement
  let dragId = ''

  const target = createMemo(() => routeTarget(route()))
  const selected = createMemo(() => tasks().find(t => t.id === target()))
  const reminders = createMemo(() => {
    const result = new Map<string, Reminder>()
    for (const item of schedule.items()) {
      const ref = item.definition.task
      if (ref?.storeId !== storeId || ref.collection !== 'todos') continue
      if (!result.has(ref.id) || !active(result.get(ref.id)!) && active(item)) result.set(ref.id, item)
    }
    return result
  })
  const reminder = (task: Task) => reminders().get(task.id)
  const deadline = (task: Task) => reminder(task)?.nextAt ?? 0
  const day = createMemo(() => new Date(now()).setHours(0, 0, 0, 0))
  const viewOf = (task: Task) => viewFor(task, reminder(task), day())
  const view = createMemo(() => selected() ? viewOf(selected()!) : routes[route()] ?? 'Today')
  const visible = createMemo(() => tasks().filter(t => viewOf(t) === view()).sort((a, b) => deadline(a) - deadline(b)))
  const completed = createMemo(() => tasks().filter(t => t.fields.completed).length)
  const blocked = () => busy() || status() !== 'Live'
  const modifying = () => blocked() || !!editing() || !!deleting() || !!plan()
  const changed = (task: Task) => tasks().find(t => t.id === task.id)?.revision !== task.revision
  const focusNew = (el: HTMLElement) => queueMicrotask(() => el.focus())

  createEffect(() => navigation.setDirty(!!draft() || !!editing() || !!plan() || busy() || schedule.pending()))
  createEffect(() => {
    if (selected()) queueMicrotask(() => listRoot?.querySelector('[aria-current]')?.scrollIntoView({ block: 'center' }))
  })

  async function call(name: string, args: object, signal = controller.signal) {
    const result = await mcp.server('todo').callTool({ name, arguments: args }, { signal })
    if (result.isError) throw Error(result.content?.[0]?.text || `${name} failed`)
    return result.structuredContent
  }

  function refresh() {
    if (reading) {
      refreshAgain = true
      return reading
    }
    reading = readSnapshots(controller.signal)
    return reading
  }

  async function readSnapshots(signal: AbortSignal) {
    try {
      do {
        refreshAgain = false
        const rows = await allTasks((name, args) => call(name, args, signal))
        if (signal.aborted) return
        const prior = new Map(tasks().map(t => [t.id, t]))
        setTasks(rows.map(t => prior.get(t.id)?.revision === t.revision ? prior.get(t.id)! : t))
        setConnectionError('')
        setStatus('Live')
      } while (refreshAgain)
    } catch (e) {
      if (!signal.aborted) disconnectList(e)
    } finally {
      if (signal === controller.signal) reading = undefined
    }
  }

  function disconnectList(reason: unknown) {
    controller.abort()
    setTasks([])
    setStatus('Disconnected')
    setConnectionError(String(reason))
  }

  async function connect() {
    controller.abort()
    reading = undefined
    controller = new AbortController()
    const { signal } = controller
    setStatus('Connecting')
    setConnectionError('')
    try {
      if (!storeId) throw Error('Todo needs the task store ID in its configuration.')
      await mcp.ready()
      if (signal.aborted) return
      const notifications = { resourceSubscriptions: [`artifacts://stores/${storeId}/collections/todos`] }
      for await (const _ of mcp.server('artifacts').listen({ notifications }, { signal })) {
        if (signal.aborted) return
        // The first message acknowledges the subscription before the initial snapshot.
        void refresh()
      }
      if (!signal.aborted) disconnectList('The live task feed closed.')
    } catch (e) {
      if (!signal.aborted) disconnectList(e)
    }
  }

  onMount(() => {
    const unsubscribe = navigation.subscribe(setRoute)
    const timer = setInterval(() => setNow(Date.now()), 1000)
    function wake() {
      if (document.hidden) return
      setNow(Date.now())
      if (status() === 'Live') void refresh()
      void schedule.refresh()
    }
    document.addEventListener('visibilitychange', wake)
    void connect()
    onCleanup(() => {
      controller.abort()
      clearInterval(timer)
      document.removeEventListener('visibilitychange', wake)
      unsubscribe()
      navigation.setDirty(false)
      feedback.destroy()
    })
  })

  async function save(name: string, args: object, after: (result: Task) => void) {
    if (blocked()) return
    setBusy(true)
    setError('')
    try {
      const result = await call(name, args)
      after(result)
    } catch (e) {
      setError(String(e))
    } finally {
      if (!controller.signal.aborted) await refresh()
      setBusy(false)
      void schedule.refresh()
    }
  }

  function create(title: string, next?: Task) {
    if (!title.trim()) return
    const idempotencyKey = next ? `next-${next.revision}` : key
    void save('create_task', { title, idempotencyKey }, result => {
      if (!next) {
        setDraft('')
        key = crypto.randomUUID()
      }
      navigation.push(taskRoute(result.id))
    })
  }
  const reference = (task: Task) => ({ id: task.id, expectedRevision: task.revision })
  function toggle(task: Task) {
    const reopen = task.fields.completed
    void save(reopen ? 'update_task' : 'complete_task', { ...reference(task), ...(reopen ? { reopen } : {}) },
      () => { if (target() === task.id) navigation.replace('/') })
  }
  function openReminder(task: Task, minutes = 30) {
    if (modifying() || !schedule.ready() || task.fields.completed) return
    setPlan({ task, initial: shortcut(minutes, Date.now()), prior: reminder(task) })
  }
  function drop(minutes: number) {
    const task = tasks().find(t => t.id === dragId)
    dragId = ''
    if (task) openReminder(task, minutes)
  }

  return <main data-dot="">
    <header class="dot-row">
      <h1>Todo</h1>
      <time>{new Date(now()).toLocaleString(undefined, { weekday: 'short', hour: '2-digit', minute: '2-digit' })}</time>
      <small role="status">{busy() ? 'Save in progress…' : status()}</small>
      <button onClick={() => feedback.open()}>Feedback</button>
    </header>
    <nav class="dot-row">
      <Segmented label="Task views" options={views} value={view()} onChange={(name: string) =>
        navigation.push(Object.keys(routes).find(path => routes[path] === name) ?? '/')} />
      <small>{completed()} of {tasks().length} done</small>
    </nav>
    <progress aria-label="Tasks complete" max={tasks().length || 1} value={completed()} />
    <Show when={connectionError()}>
      <p role="alert">{connectionError()} <button onClick={connect}>Reconnect</button></p>
    </Show>
    <Show when={error()}><p role="alert">{error()}</p></Show>
    <Show when={schedule.pending()}><p role="status">Wait for the server to confirm this change.</p></Show>
    <Show when={schedule.error()}>
      <p role="alert">{schedule.error()} <button onClick={() => {
        schedule.clearError()
        void schedule.refresh()
      }}>Refresh reminders</button></p>
    </Show>
    <div class="workspace" classList={{ timers: view() === 'Timers' }}>
      <section>
        <form class="dot-row" data-feedback-private="" onSubmit={e => { e.preventDefault(); create(draft().trim()) }}>
          <input aria-label="New task" placeholder="What needs to get done?" maxLength={200} value={draft()} disabled={busy()}
            onInput={e => { setDraft(e.currentTarget.value); key = crypto.randomUUID() }} />
          <button class="primary" disabled={modifying() || !draft().trim()}>Add task</button>
        </form>
        <Show when={editing()}>{task =>
          <form class="dot-panel" data-feedback-private="" onSubmit={e => {
            e.preventDefault()
            if (!changed(task())) void save('update_task', { ...reference(task()), title: task().fields.title }, () => edit(undefined))
          }}>
            <label>Edit task
              <input ref={focusNew} maxLength={200} value={task().fields.title} disabled={busy()}
                onInput={e => edit({ ...task(), fields: { ...task().fields, title: e.currentTarget.value } })} />
            </label>
            <Show when={changed(task())}>
              <p role="alert">This task changed or is unavailable. Your draft remains here.</p>
              <Show when={tasks().find(t => t.id === task().id)}>{latest =>
                <button type="button" onClick={() => edit({ ...latest(), fields: task().fields })}>
                  Keep my draft over “{latest().fields.title}”
                </button>
              }</Show>
            </Show>
            <div class="dot-row">
              <button class="primary" disabled={blocked() || changed(task()) || !task().fields.title.trim()}>Save</button>
              <button type="button" disabled={busy()} onClick={() => edit(undefined)}>Cancel</button>
            </div>
          </form>
        }</Show>
        <Show when={deleting()}>{task =>
          <div class="dot-panel" data-feedback-private="">
            <p ref={focusNew} tabIndex={-1}>{changed(task()) ? 'Task changed or unavailable. Cancel and review the list.'
              : `Delete “${task().fields.title}” for everyone?`}</p>
            <div class="dot-row">
              <button class="danger" disabled={blocked() || changed(task())} onClick={() => save('delete_task', reference(task()), () => {
                if (target() === task().id) navigation.replace('/')
                remove(undefined)
              })}>Confirm delete</button>
              <button disabled={busy()} onClick={() => remove(undefined)}>Cancel</button>
            </div>
          </div>
        }</Show>
        <Show when={plan()}>{item =>
          <ReminderEditor task={item().task} storeId={storeId} initial={item().initial} prior={item().prior}
            stale={changed(item().task) || reminder(item().task)?.revision !== item().prior?.revision}
            schedule={schedule} close={() => setPlan(undefined)} />
        }</Show>
        <Show when={target() && status() === 'Live' && !selected()}>
          <p role="alert">This task no longer exists or you no longer have access.
            <button onClick={() => navigation.replace('/')}>Back to today</button>
          </p>
        </Show>
        <Show when={view() !== 'Timers'}>
          <Show when={schedule.ready() && !modifying() && visible().some(t => !t.fields.completed)}>
            <div class="dot-row slots" aria-label="Drop a task to preview a reminder">
              <small>Drag a task here</small>
              <For each={[10, 30, 60, 0]}>{minutes =>
                <span onDragOver={e => { if (dragId) e.preventDefault() }}
                  onDrop={e => { e.preventDefault(); drop(minutes) }}>
                  {minutes ? minutes === 60 ? '1 hour' : `${minutes} min` : 'Tomorrow'}
                </span>
              }</For>
            </div>
          </Show>
          <ul class="tasks" ref={listRoot} data-feedback-private="">
            <For each={visible()} fallback={<li>{status() === 'Live' ? 'No tasks in this view.' : status()}</li>}>
              {task => <li aria-current={task.id === target() ? 'true' : undefined}>
                <div class="dot-row">
                  <input type="checkbox" aria-label={task.fields.title} checked={task.fields.completed} disabled={modifying()}
                    onChange={e => { e.currentTarget.checked = task.fields.completed; toggle(task) }} />
                  <a classList={{ complete: task.fields.completed }} href={navigation.href(taskRoute(task.id))}
                    draggable={schedule.ready() && !modifying() && !task.fields.completed}
                    onDragStart={e => { dragId = task.id; e.dataTransfer?.setData('text/plain', 'Todo') }}
                    onDragEnd={() => { dragId = '' }}>{task.fields.title}</a>
                </div>
                <div class="dot-row">
                  <Show when={task.fields.completed} fallback={
                    <Show when={paired}>
                      <button disabled={modifying() || !schedule.ready()} onClick={() => openReminder(task)}>
                        {reminder(task) && active(reminder(task)!) ? 'Change time' : 'Remind me'}
                      </button>
                    </Show>
                  }>
                    <button disabled={modifying()} onClick={() => create(task.fields.title, task)}>Next occurrence</button>
                  </Show>
                  <button disabled={modifying()} onClick={() => edit(task)}>Edit</button>
                  <button class="danger" disabled={modifying()} onClick={() => remove(task)}>Delete</button>
                </div>
                <Show when={!task.fields.completed && reminder(task)}>{item =>
                  <ReminderCard compact schedule={schedule} item={item()} now={now()} label="Personal reminder" />
                }</Show>
              </li>}
            </For>
          </ul>
        </Show>
      </section>
      <Timers schedule={schedule} now={now()} paired={paired} showHistory={view() === 'Timers'} />
    </div>
    <Show when={paired && storeId}><Preferences storeId={storeId} /></Show>
  </main>
}
