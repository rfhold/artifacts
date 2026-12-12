import { connectNavigation, readRoute, routeURL, setDirty } from './index.mjs'

const embedded = window.parent !== window
const launch = embedded && location.hash.startsWith('#launch=') && !window.__artifactsPwa
const start = launch
  ? new URL(decodeURIComponent(location.hash.slice(8)), document.referrer)
  : new URL(location.href)
const prefix = (launch ? start.pathname.match(/^\/launch\/[^/]+/) :
  start.pathname.match(/^\/builds\/[^/]+/))?.[0] ?? ''
const base = start.origin + prefix
if (window.__artifactsPwa) start.searchParams.delete('__build')
const read = url => readRoute(url, prefix)
let route = read(start)
const listeners = new Set()

function change(next) {
  if (next === route) return
  route = next
  for (const listener of listeners) listener(route)
}

const send = embedded && connectNavigation(route, change)
if (embedded) {
  // Native clicks would navigate the sandbox instead of its host.
  window.addEventListener('click', event => {
    if (event.defaultPrevented || event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
    const link = event.target.closest?.('a[href]')
    if (!link || link.hasAttribute('download') || (link.target && link.target !== '_self')) return
    const url = new URL(link.href)
    if (url.origin !== start.origin || url.search !== start.search || !url.pathname.startsWith(prefix + '/')) return
    event.preventDefault()
    go(read(url), false)
  })
} else {
  const sync = () => change(read(location))
  window.addEventListener('popstate', sync)
  window.addEventListener('hashchange', sync)
}

function go(next, replace) {
  const url = routeURL(next, base, start.search)
  const target = read(url)
  if (target === route) return
  if (send) send(target, replace)
  else if (replace) history.replaceState(null, '', url)
  else history.pushState(null, '', url)
  change(target)
}

export const navigation = {
  setDirty,
  current: () => route,
  href: next => routeURL(next, base, start.search).href,
  push: next => go(next, false),
  replace: next => go(next, true),
  subscribe(listener) {
    listeners.add(listener)
    listener(route)
    return () => { listeners.delete(listener) }
  },
}
