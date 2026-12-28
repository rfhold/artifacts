import { disconnect, savePdf, standalone } from 'shell:bridge'
import { el, esc, sheet, stage } from 'shell:dots'
import { createScene } from 'shell:geometry'
import { label } from './faktory.js'
import { createStore } from './store.js'
import views from './views.js'

const QUIET = 20000

export function mount(root) {
  const s = createStore()
  let shown, picked = false, touched = 0
  s.pick = () => pick(root, s)
  s.more = () => more(root, s)
  try { createScene(document.createElement('div')) }
  catch { el('<p class="fk-none">This browser cannot draw 3D</p>', root); return () => root.replaceChildren() }
  const list = views.map(v => ({ ...v, run(app, store) { shown = v.name; v.run(app, store) } }))
  const { bar, show } = stage(root, s, list, { recall: async () => s.sheets ? 'Sheets' : 'Shelf', remember: () => { picked = true } })
  bar.action('Versions, files and requests', 'M4 7h16M4 12h16M4 17h10', s.more)
  const touch = () => { touched = Date.now() }
  root.addEventListener('pointerdown', touch, true)
  // Bench opens by itself while something is being made, unless someone is using another view.
  s.on(() => {
    if (!s.busy) { picked = false; return }
    if (shown === 'Shelf' && !picked && !s.id && Date.now() - touched > QUIET && !root.querySelector('.sheet')) show(0)
  })
  s.start()
  return () => { s.close(); root.replaceChildren() }
}

function pick(root, s) {
  const { body, close } = sheet(root, s, 'Models'), ul = el('<ul></ul>', body)
  const ids = [...new Set([...s.work.map(w => w.model_id), ...s.models.map(m => m.id)])]
  for (const id of ids) {
    const w = s.work.find(w => w.model_id === id), note = w?.state === 'building' ? 'Building' : w?.draft ? 'Being worked on' : ''
    const li = el(`<li><button class="fk-row${id === s.focus ? ' on' : ''}"><span class="name">${esc(s.nameOf(id))}</span><small>${note}</small></button></li>`, ul)
    li.firstElementChild.onclick = () => { close(); s.look(id) }
  }
  if (!ids.length) el('<li class="none">No models yet</li>', ul)
}

function more(root, s) {
  const id = s.focus
  if (!id) return pick(root, s)
  const { body, foot, closed, close } = sheet(root, s, s.nameOf(id))
  const [asked, versions, files] = ['asked', 'versions', 'files'].map(() => el('<section></section>', body))
  let open = true
  const off = s.on(() => requests())
  closed(() => { open = false; off() })
  function requests() {
    asked.replaceChildren()
    if (id !== s.bench || !s.requests.length) return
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
    const ul = el('<ul></ul>', versions), now = id === s.id ? s.version : null
    for (const version of [null, ...list.map(r => r.version)]) {
      const li = el(`<li><button class="fk-row${version === now ? ' on' : ''}"><span class="name">${version ?? 'Newest'}</span></button></li>`, ul)
      li.firstElementChild.onclick = () => { close(); s.choose(id, version) }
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
  el('<button>All models</button>', foot).onclick = () => { close(); pick(root, s) }
  if (standalone()) el('<button>Sign out on this device</button>', foot).onclick = async () => {
    try { await disconnect(); location.replace('/') } catch (e) { s.toast(e.message) }
  }
}
