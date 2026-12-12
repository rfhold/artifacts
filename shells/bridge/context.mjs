import { navigation } from './navigation.mjs'
import { routeURL } from './index.mjs'

const { artifactId, version, title, imports } = JSON.parse(document.getElementById('artifact-context').textContent)
const search = new URLSearchParams(location.search)
search.delete('__build')
search.delete('__frame')

export const context = Object.freeze({
  artifactId, version, title,
  buildId: window.__artifactBuild,
  origin: location.origin,
  get url() {
    return routeURL(navigation.current(), location.origin, search.toString()).href
  },
  store(name, slot) {
    const bindings = imports?.[name]?.bindings
    if (!bindings || !Object.hasOwn(bindings, slot)) throw Error(`Missing store mapping: ${name}.${slot}`)
    return { storeId: bindings[slot], alias: `dep.${name}.${slot}` }
  },
})
