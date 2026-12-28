export function valid(path) {
  return path.split('/').every(part => !['', '.', '..'].includes(part.trim()) && !part.includes('\\'))
}

export function route(path) {
  return '/' + path.split('/').map(encodeURIComponent).join('/')
}

export function resolve(from, href, home) {
  if (/^(?:[a-z][\w+.-]*:|\/\/)|\\/i.test(href)) return
  const hash = href.indexOf('#')
  const fragment = hash < 0 ? '' : href.slice(hash)
  const raw = href.split(/[?#]/)[0]
  if (!raw) return { path: from, fragment }
  const parts = raw.startsWith('/') ? [] : from.split('/').slice(0, -1)
  for (const segment of raw.split('/')) {
    let part
    try { part = decodeURIComponent(segment) } catch { return }
    if (part === '..') {
      if (!parts.length) return
      parts.pop()
    } else if (part && part !== '.') {
      if (part.includes('/') || !valid(part)) return
      parts.push(part)
    }
  }
  if (!parts.length) return { path: home, fragment }
  if (raw.endsWith('/')) parts.push('README.md')
  return { path: parts.join('/'), fragment }
}

export function tree(paths, query) {
  const root = { folders: new Map(), files: [] }
  const filter = query.trim().toLowerCase()
  for (const path of paths) {
    if (!path.toLowerCase().includes(filter)) continue
    const parts = path.split('/')
    const name = parts.pop()
    let node = root
    let prefix = ''
    for (const part of parts) {
      prefix += part + '/'
      if (!node.folders.has(part)) {
        node.folders.set(part, { prefix, folders: new Map(), files: [] })
      }
      node = node.folders.get(part)
    }
    node.files.push({ name, path })
  }
  return root
}

export function destination(from, href, home, files) {
  const target = resolve(from, href, home)
  if (!target) return
  const { path, fragment } = target
  const match = [path, path + '.md', path + '/README.md'].find(p => files.has(p))
  return { path: match ?? path, fragment, found: !!match }
}

export function referringPages(index, path, home, files) {
  if (!files.has(path)) return []
  const sources = []
  for (const [from, page] of index) {
    if (from !== path && page.revision === files.get(from)?.revision &&
        page.links.some(href => destination(from, href, home, files)?.path === path)) sources.push(from)
  }
  return sources
}

// Trim unchanged edges in linear time, even for large replacements.
export function changes(saved, draft) {
  const before = saved.split('\n')
  const after = draft.split('\n')
  let start = 0
  while (start < before.length && before[start] === after[start]) start++
  let end = before.length
  let last = after.length
  while (end > start && last > start && before[end - 1] === after[last - 1]) {
    end--
    last--
  }
  return { line: start + 1, before: before.slice(start, end).join('\n'), after: after.slice(start, last).join('\n') }
}

export function encode(bytes) {
  let text = ''
  for (let i = 0; i < bytes.length; i += 32768) {
    text += String.fromCharCode(...bytes.subarray(i, i + 32768))
  }
  return btoa(text)
}

export function imageType(path, type) {
  const ext = path.split('.').pop().toLowerCase()
  if (/^image\/(png|jpeg|webp|avif|gif|bmp|svg\+xml)$/i.test(type)) return type
  return new Map(['png', 'jpeg', 'webp', 'avif', 'gif', 'bmp'].map(t => [t, `image/${t}`]))
    .set('jpg', 'image/jpeg').set('svg', 'image/svg+xml').get(ext)
}

export function preview(path, object, data) {
  const image = imageType(path, object.contentType)
  if (image) return { image: `data:${image};base64,${data}` }
  const bytes = Uint8Array.from(atob(data), c => c.charCodeAt(0))
  if (!bytes.includes(0)) {
    try {
      return { text: new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes) }
    } catch { /* Binary file */ }
  }
  return {}
}
