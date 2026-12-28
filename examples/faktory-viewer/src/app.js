import { disconnect, savePdf, standalone } from 'shell:bridge'
import { el, esc, sheet, stage } from 'shell:dots'
import { createScene } from 'shell:geometry'
import { label } from './faktory.js'
import { createStore } from './store.js'
import views, { wall } from './views.js'

const QUIET = 20000

export function mount(root) {
  const s = createStore(), life = new AbortController()
  let shown, home = false, touched = 0, tapped = false
  try { createScene(document.createElement('div')) } catch { s.flat = true }
  s.more = () => more(root, s)
  s.looking = part => [...root.querySelectorAll('.fk-head p, .fk-head h1'), { textContent: part ? label(part) : '' }].map(n => n.textContent.trim()).filter(Boolean).join(', ').slice(0, 500)
  const list = views.map(v => ({ ...v, run(app, store) {
    home = !s.id
    shown = home ? null : v.name
    frame()
    if (home) wall(app, store)
    else if (s.flat && v.solid) el('<p class="fk-none">This browser cannot draw 3D. Sheets still work.</p>', app)
    else v.run(app, store)
  } }))
  const { bar, show } = stage(root, s, list, { recall: async () => s.view, remember: (_, view) => {
    if (!s.id) return
    // The bar shows the view itself after this.
    tapped = true
    s.go({ view })
    tapped = false
  } })
  const tabs = bar.node.firstElementChild
  const menu = bar.action('Versions, files and requests', 'M4 7h16M4 12h16M4 17h10', s.more)
  const back = bar.action('All models', 'M14.5 5l-7 7 7 7', s.home)
  bar.node.prepend(back)
  function frame() {
    back.hidden = tabs.hidden = home
    menu.hidden = home && !standalone() && !s.session?.link
    menu.title = home ? 'More' : 'Versions, files and requests'
    menu.setAttribute('aria-label', menu.title)
  }
  // This listener comes first, so a view never hears about a model it is leaving.
  s.on(() => { if (!tapped && (s.id ? s.view : null) !== shown) show(views.findIndex(v => v.name === s.view)) })
  root.addEventListener('pointerdown', () => { touched = Date.now() }, { capture: true, signal: life.signal })
  addEventListener('keydown', e => { if (e.key === 'Escape' && s.id && !root.querySelector('.sheet') && !e.target.closest?.('input')) s.home() }, { capture: true, signal: life.signal })
  s.on(frame)
  // The shelf turns into the bench by itself once per piece of work, unless someone is using it.
  let followed
  s.on(() => {
    const id = s.busy?.model_id
    if (id === followed) return
    if (id && !home) followed = id
    else if (id && Date.now() - touched > QUIET && !root.querySelector('.sheet')) { followed = id; s.go({ id, version: null, view: 'Bench' }) }
    else if (!id) followed = undefined
  })
  s.start()
  return () => { life.abort(); s.close(); root.replaceChildren() }
}

/* What the linked session was asked, and what it answered. */
function talk(s, section, closed) {
  if (!s.session?.link) return
  const about = s.looking()
  el(`<h3>${esc(s.session.link.label ?? 'Your session')}</h3>`, section)
  const ul = el('<ul class="fk-talk"></ul>', section)
  const ask = el('<form class="adder"><input aria-label="Ask about this view" placeholder="Ask about this view" autocomplete="off" maxlength="4000" enterkeyhint="send"></form>', section), [input] = ask.children
  const fill = () => ul.replaceChildren(...(s.session?.messages ?? []).slice(-5).map(m =>
    el(`<li><span class="name">${esc(m.text)}<small>${esc(m.reply ?? 'Waiting for an answer')}</small></span></li>`)))
  fill()
  closed(s.on(fill))
  ask.onsubmit = async e => {
    e.preventDefault()
    const text = input.value.trim()
    if (!text || input.readOnly) return
    input.readOnly = true
    try { await s.tell(text, about); input.value = '' } catch (error) { s.toast(error.message) }
    input.readOnly = false
  }
}

function more(root, s) {
  const { id } = s
  const { body, foot, closed, close } = sheet(root, s, id ? s.nameOf(id) : 'Faktory')
  if (standalone()) el('<button>Sign out on this device</button>', foot).onclick = async () => {
    try { await disconnect(); location.replace('/') } catch (e) { s.toast(e.message) }
  }
  let open = true
  talk(s, el('<section></section>', body), closed)
  closed(() => { open = false })
  if (!id) return
  const [asked, versions, files] = ['asked', 'versions', 'files'].map(() => el('<section></section>', body))
  closed(s.on(() => requests()))
  function requests() {
    asked.replaceChildren()
    if (id !== s.id || !s.requests.length) return
    el('<h3>Waiting to be changed</h3>', asked)
    const ul = el('<ul></ul>', asked)
    for (const r of s.requests) {
      const li = el(`<li><span class="name">${r.part ? `<b>${esc(label(r.part))}</b> ` : ''}${esc(r.text)}</span><button class="plain">Remove</button></li>`, ul)
      li.lastElementChild.onclick = () => { li.style.opacity = .4; s.unask(id, r).catch(e => { li.style.opacity = 1; s.toast(e.message) }) }
    }
  }
  requests()
  if (s.model(id)) s.releases(id).then(list => {
    if (!open || !list.length) return
    el('<h3>Versions</h3>', versions)
    const ul = el('<ul></ul>', versions), now = s.version
    for (const version of [null, ...list.map(r => r.version)]) {
      const li = el(`<li><button class="fk-row${version === now ? ' on' : ''}"><span class="name">${version ?? 'Newest'}</span></button></li>`, ul)
      li.firstElementChild.onclick = () => { close(); s.go({ version }) }
    }
  }).catch(() => {})
  s.latest(id).then(async o => {
    const prints = [...(o.printSet ? [{ name: 'All printed parts', uri: o.printSet }] : []), ...o.outputs.filter(v => v.print).map(v => ({ name: label(v.id), uri: v.print }))]
    if (!open || !prints.length && !o.pdf) return
    el('<h3>Files</h3>', files)
    const ul = el('<ul></ul>', files)
    if (o.pdf) {
      const li = el('<li><button class="fk-row"><span class="name">Instructions</span><small>PDF</small></button></li>', ul)
      const data = s.bytes(o.pdf, 'application/pdf')
      data.catch(() => {})
      li.firstElementChild.onclick = async () => { try { await savePdf(await data, `${id}-instructions`) } catch (e) { s.toast(e.message) } }
    }
    for (const p of prints) {
      const { url } = await s.print(p.uri).catch(() => ({}))
      if (!open) return
      if (url) el(`<li><a class="fk-row" href="${esc(url)}" target="_blank" rel="noopener noreferrer"><span class="name">${esc(p.name)}</span><small>${p.uri === o.printSet ? 'ZIP' : 'STL'}</small></a></li>`, ul)
    }
  }).catch(() => {})
}
