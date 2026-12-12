import { For, Show, createSignal, onCleanup, onMount } from 'solid-js'
import { disconnect, mcp, notifications, standalone } from 'shell:bridge'
import { config } from 'shell:config'
import { navigation } from 'shell:navigation'
import { createFeedback } from 'artifact:feedback'
import { createComments } from 'artifact:comments'
import './style.css'

type Task = { id: string; revision: string; title: string; completed: boolean }

function Preferences(props: { storeId: string }) {
  const id = 'new-todos'
  const [enabled, setEnabled] = createSignal(false)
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
    setEnabled(rules.some(rule => rule.id === id))
  }))

  async function toggle() {
    if (enabled()) {
      await notifications.unsubscribe(id)
      setEnabled(false)
      return
    }
    if (await notifications.requestPermission() !== 'granted') {
      throw Error('Allow notifications in your browser settings, then try again.')
    }
    await notifications.subscribe({
      id, server: 'artifacts',
      event: { name: 'record.created', arguments: { storeId: props.storeId, collection: 'todos' } },
      notification: {
        title: 'New todo', body: '{{after.title}}', url: '/todos/{{recordId}}', tag: 'todo-{{recordId}}',
      },
    })
    setEnabled(true)
  }

  return <footer>
    <button disabled={busy()} onClick={() => update(toggle)}>
      {enabled() ? 'Turn off new task notifications' : 'Notify me about new tasks'}
    </button>
    <button class="danger" disabled={busy()} onClick={() => update(async () => {
      await disconnect()
      location.replace('/')
    })}>Disconnect device</button>
    <Show when={error()}><p role="alert">{error()}</p></Show>
  </footer>
}

export default function App() {
  const feedback = createFeedback({ binding: 'feedback' })
  const comments = createComments({ binding: 'comments' })
  let listRoot!: HTMLUListElement
  const [tasks, setTasks] = createSignal<Task[]>([])
  const [filter, setFilter] = createSignal('All')
  const [draft, setDraft] = createSignal('')
  const [editing, edit] = createSignal<Task>()
  const [busy, setBusy] = createSignal(true)
  const [error, setError] = createSignal('')
  const [status, setStatus] = createSignal('Connecting')
  const [paired, setPaired] = createSignal(false)
  const [targetId, setTargetId] = createSignal<string>()
  const done = () => tasks().filter(t => t.completed).length
  const visible = () => tasks().filter(t => filter() === 'All' || t.completed === (filter() === 'Done'))
  const controller = new AbortController()
  const { signal } = controller
  let storeId: string
  let generation = 0
  const server = () => mcp.server('artifacts')

  async function call(name: string, args: object) {
    const result = await server().callTool({ name, arguments: args }, { signal })
    if (result.isError) throw Error(result.content?.[0]?.text || `${name} failed`)
    return result.structuredContent
  }

  async function list(name: string, field: string, args: object) {
    const rows = []
    let cursor = ''
    do {
      const page = await call(name, { ...args, cursor })
      rows.push(...page[field])
      cursor = page.nextCursor
    } while (cursor)
    return rows
  }

  async function refresh() {
    const current = ++generation
    const rows = await list('find_records', 'records', { storeId, collection: 'todos' })
    if (current === generation) {
      setTasks(rows.map(r => ({ ...JSON.parse(r.fieldsJson), id: r.key.id, revision: r.revision })))
    }
  }

  async function connect() {
    try {
      await mcp.ready()
      if (signal.aborted) return
      const stores = await list('list_stores', 'stores', {})
      const storeName = config.storeName ?? 'Example Todo'
      const [store, duplicate] = stores.filter(s => s.spec.name === storeName)
      if (duplicate) throw Error(`More than one store has the name ${storeName}.`)
      if (!store) throw Error(`Cannot find the ${storeName} store.`)
      storeId = store.id
      await refresh()
      setPaired(standalone())
      setBusy(false)
      if (targetId()) scrollToTask()
      const notifications = { resourceSubscriptions: [`artifacts://stores/${storeId}/collections/todos`] }
      for await (const _ of server().listen({ notifications }, { signal })) {
        setStatus('Live')
        await refresh()
      }
      setStatus('Disconnected')
    } catch (e) {
      if (!signal.aborted) {
        setError(String(e))
        setStatus('Disconnected')
      }
    }
  }

  function scrollToTask() {
    listRoot.querySelector('li[aria-current]')?.scrollIntoView({ block: 'center' })
  }

  onMount(() => {
    const unsubscribe = navigation.subscribe((route: string) => {
      setTargetId(route.match(/^\/todos\/([^/#?]+)/)?.[1])
      setFilter('All')
      if (targetId()) scrollToTask()
    })
    const attachment = comments.attach(listRoot, { resource: { id: 'todos', title: 'Todo', path: '/' } })
    void connect()
    onCleanup(() => {
      unsubscribe()
      controller.abort()
      attachment.destroy()
      comments.destroy()
      feedback.destroy()
    })
  })

  async function save(task?: Task, remove = false) {
    if (busy()) return
    const title = (task?.title ?? draft()).trim()
    if (!remove && !title) return
    const id = task?.id ?? Array.from(crypto.getRandomValues(new Uint8Array(12)), n => (n & 31).toString(32)).join('')
    const key = { collection: 'todos', id }
    const target = task ? { key, expectedRevision: task.revision } : { key }
    const fieldsJson = JSON.stringify({ title, completed: task?.completed ?? false })
    const mutation = remove ? { delete: target } : { put: { ...target, fieldsJson } }
    setBusy(true)
    setError('')
    try {
      await call('write_batch', { storeId, mutations: [mutation] })
      if (!task) {
        setDraft('')
        setFilter('All')
      } else if (editing()?.id === task.id) edit(undefined)
    } catch (e) {
      setError(String(e))
    } finally {
      await refresh().catch(e => setError(String(e)))
      setBusy(false)
    }
  }

  return <main>
    <header>
      <div><small>Task list</small><h1>Todo</h1></div>
      <span classList={{ live: status() === 'Live' }}>{status()}</span>
      <button onClick={() => feedback.open()}>Feedback</button>
      <button onClick={() => comments.openPanel()}>Comments</button>
    </header>
    <Show when={status() === 'Disconnected'}>
      <button onClick={() => location.reload()}>Reconnect</button>
    </Show>
    <Show when={error()}><p role="alert">{error()}</p></Show>
    <form data-feedback-private="" onSubmit={e => { e.preventDefault(); void save() }}>
      <input aria-label="New task" placeholder="What needs to get done?" value={draft()} disabled={busy()}
        onInput={e => setDraft(e.currentTarget.value)} />
      <button class="primary" disabled={busy() || !draft().trim()}>Add task</button>
    </form>
    <nav>
      <For each={['All', 'Open', 'Done']}>{name =>
        <button aria-pressed={filter() === name} onClick={() => setFilter(name)}>{name}</button>
      }</For>
      <span>{done()} of {tasks().length} done</span>
    </nav>
    <progress aria-label="Tasks complete" max={tasks().length || 1} value={done()} />
    <Show when={editing()}>{item =>
      <form data-feedback-private="" onSubmit={e => { e.preventDefault(); void save(item()) }}>
        <input aria-label="Edit task" value={item().title} disabled={busy()}
          onInput={e => edit({ ...item(), title: e.currentTarget.value })} />
        <button class="primary" disabled={busy() || !item().title.trim()}>Save</button>
        <button type="button" disabled={busy()} onClick={() => edit(undefined)}>Cancel</button>
      </form>
    }</Show>
    <ul ref={listRoot}>
      <For each={visible()} fallback={<li class="empty">{busy() ? 'Please wait…' : tasks().length ? 'No tasks in this view.' : 'Add your first task above.'}</li>}>
        {task => <li data-comment-id={task.id} aria-current={encodeURIComponent(task.id) === targetId() ? 'true' : undefined}>
          <label classList={{ complete: task.completed }}>
            <input type="checkbox" checked={task.completed} disabled={busy() || !!editing()}
              onChange={e => {
                e.currentTarget.checked = task.completed
                void save({ ...task, completed: !task.completed })
              }} />
            {task.title}
          </label>
          <button disabled={busy() || !!editing()} onClick={() => edit(task)}>Edit</button>
          <button class="danger" disabled={busy() || !!editing()} onClick={() => save(task, true)}>Delete</button>
        </li>}
      </For>
    </ul>
    <Show when={paired()}><Preferences storeId={storeId} /></Show>
  </main>
}
