import { disconnect, notifications, recall, remember, standalone } from 'shell:bridge'
import { config } from 'shell:config'
import { navigation } from 'shell:navigation'
import { el, esc, mark, toaster, viewBar } from 'shell:dots'
import { routeTarget } from './model'
import { createStore } from './store.js'
import views from './views.js'

export function mount(root, feedback) {
  const s = createStore(config.storeId)
  let app, current, off = []
  const bar = viewBar(root, views, i => { remember('view', views[i].name); show(i) })
  bar.action('Done tasks and settings', 'M4 7l2.5 2.5L11 5M4 17l2.5 2.5L11 15M14 7h6M14 17h6', () => sheet(root, s, feedback))
  s.status = bar.status

  function show(i) {
    current = i
    app?.remove()
    off.forEach(f => f())
    off = []
    app = el('<div class="app" data-feedback-private=""></div>', root)
    s.toast = toaster(app)
    // A view follows the tasks only while it is on screen.
    const view = Object.create(s, { on: { value: f => off.push(s.on(f)) }, toast: { get: () => s.toast } })
    views[i].run(app, view)
    bar.select(i)
  }
  const open = route => {
    const id = routeTarget(route)
    if (!id || id === s.focus) return
    s.focus = id
    if (current !== undefined) show(current)
  }
  open(navigation.current())
  const leave = navigation.subscribe(open)

  // Open in the view this browser used last, without waiting long for it.
  Promise.race([recall('view'), new Promise(done => setTimeout(done, 800))]).catch(() => {}).then(name => {
    if (current === undefined) show(Math.max(0, views.findIndex(v => v.name === name)))
  })
  s.start()
  return () => { leave(); s.close(); root.replaceChildren() }
}

function sheet(root, s, feedback) {
  const node = el(`<section class="sheet" role="dialog" aria-label="Done"><header><h2>Done</h2><button aria-label="Close"><svg viewBox="0 0 24 24"><path d="M5 5l14 14M5 19L19 5"/></svg></button></header><ul data-feedback-private=""></ul><footer></footer></section>`, root)
  const [head, ul, foot] = node.children
  const before = s.toast
  const close = () => { stop(); s.toast = before; node.remove(); removeEventListener('keydown', key, true) }
  const key = e => {
    if (e.key === 'Escape') close()
    e.stopPropagation()
  }
  addEventListener('keydown', key, true)
  head.lastElementChild.onclick = close
  head.lastElementChild.focus()
  s.toast = toaster(node)
  function draw() {
    ul.replaceChildren(...s.finished().reverse().map(t => {
      const li = el(`<li>${mark(esc(t.title)).replace('Finish', 'Reopen')}<span class="name">${esc(t.title)}</span><button class="plain">Delete</button></li>`)
      li.firstElementChild.onclick = () => s.set(t, { done: false }, 'Back on the list')
      li.lastElementChild.onclick = () => s.drop(t)
      return li
    }))
    if (!ul.children.length) ul.append(el(`<li class="none">${s.ready ? 'Finished tasks collect here.' : 'Loading'}</li>`))
  }
  const stop = s.on(draw)
  draw()
  if (standalone() && config.storeId) alerts(foot, text => s.toast(text))
  el('<button>Send feedback</button>', foot).onclick = () => { close(); feedback.open() }
  if (standalone()) el('<button>Sign out on this device</button>', foot).onclick = async () => {
    try { await disconnect(); location.replace('/') } catch (error) { s.toast(error.message) }
  }
}

/* New tasks from other people or agents. */
async function alerts(foot, say) {
  const id = 'new-todos'
  const button = el('<button aria-pressed="false">Tell me about new tasks</button>', foot)
  let on = false
  const set = v => { on = v; button.setAttribute('aria-pressed', v) }
  button.onclick = async () => {
    set(!on)
    try {
      if (!on) return await notifications.unsubscribe(id)
      if (await notifications.requestPermission() !== 'granted') throw Error('This browser blocks notifications')
      await notifications.subscribe({
        id, server: 'artifacts',
        event: { name: 'record.created', arguments: { storeId: config.storeId, collection: 'todos' } },
        notification: { title: 'New task', body: '{{after.title}}', url: '/todos/{{recordId}}', tag: 'todo-{{recordId}}' },
      })
    } catch (error) {
      set(!on)
      say(error.message)
    }
  }
  try { set((await notifications.listSubscriptions()).some(rule => rule.id === id)) } catch { /* Leave it off. */ }
}
