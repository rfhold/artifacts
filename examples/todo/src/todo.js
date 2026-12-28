import { disconnect, notifications, recall, remember, standalone } from 'shell:bridge'
import { config } from 'shell:config'
import { navigation } from 'shell:navigation'
import { el, esc, mark, sheet, stage } from 'shell:dots'
import { routeTarget } from './model'
import { createStore } from './store.js'
import views from './views.js'

export function mount(root, feedback) {
  const s = createStore(config.storeId)
  const { bar, redraw } = stage(root, s, views, { recall, remember })
  bar.action('Done tasks and settings', 'M4 7l2.5 2.5L11 5M4 17l2.5 2.5L11 15M14 7h6M14 17h6', () => done(root, s, feedback))
  const open = route => {
    const id = routeTarget(route)
    if (!id || id === s.focus) return
    s.focus = id
    redraw()
  }
  open(navigation.current())
  const leave = navigation.subscribe(open)
  s.start()
  return () => { leave(); s.close(); root.replaceChildren() }
}

function done(root, s, feedback) {
  const { body, foot, close, closed } = sheet(root, s, 'Done')
  const ul = el('<ul></ul>', body)
  function draw() {
    ul.replaceChildren(...s.finished().reverse().map(t => {
      const li = el(`<li>${mark(esc(t.title)).replace('Finish', 'Reopen')}<span class="name">${esc(t.title)}</span><button class="plain">Delete</button></li>`)
      li.firstElementChild.onclick = () => s.set(t, { done: false }, 'Back on the list')
      li.lastElementChild.onclick = () => s.drop(t)
      return li
    }))
    if (!ul.children.length) ul.append(el(`<li class="none">${s.ready ? 'Finished tasks collect here.' : 'Loading'}</li>`))
  }
  closed(s.on(draw))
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
