export function json(value) {
  return JSON.stringify(value, (_, v) => typeof v === 'bigint' ? JSON.rawJSON(String(v)) : v, 2)
}

export function parse(text) {
  return JSON.parse(text, (_, v, token) => {
    if (typeof v !== 'number' || Number.isSafeInteger(v)) return v
    if (!token && Number.isInteger(v)) throw Error('This browser cannot preserve large integers.')
    return /^-?\d+$/.test(token?.source) ? BigInt(token.source) : v
  })
}

export function args(text) {
  const value = parse(text)
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw Error('Enter a JSON object.')
  return value
}

const expression = /\{([+#./;?&]?)([^{}]+)\}/g
const name = spec => spec.split(/[:*]/)[0]

export function variables(template) {
  return [...new Set([...template.matchAll(expression)].flatMap(m => m[2].split(',').map(name)))]
}

function encode(value, reserved) {
  const escaped = encodeURIComponent(value).replace(/[!'()*]/g, c => '%' + c.charCodeAt(0).toString(16).toUpperCase())
  if (!reserved) return escaped
  return escaped.replace(/%[\dA-F]{2}/g, code => {
    const c = String.fromCharCode(parseInt(code.slice(1), 16))
    return ":/?#[]@!$&'()*+,;=".includes(c) ? c : code
  })
}

export function expand(template, values) {
  return template.replace(expression, (_, op, specs) => {
    const parts = []
    const escape = value => encode(String(value), op === '+' || op === '#')
    const named = [';', '?', '&'].includes(op)
    const format = (key, text) => named ? `${key}${op === ';' && !text ? '' : '=' + text}` : text
    for (const spec of specs.split(',')) {
      const key = name(spec)
      const value = values.get(key)
      if (value == null) continue
      const length = Number(spec.split(':')[1])
      if (typeof value !== 'object') {
        const text = length ? [...String(value)].slice(0, length).join('') : value
        parts.push(format(key, escape(text)))
        continue
      }
      if (length) throw Error(`Prefix lengths require a scalar: ${key}.`)
      const items = []
      for (const [name, item] of Object.entries(value)) {
        if (item == null || typeof item === 'object') throw Error(`Use a flat list or object for ${key}.`)
        const text = escape(item)
        if (!spec.endsWith('*')) {
          if (!Array.isArray(value)) items.push(escape(name))
          items.push(text)
        } else if (Array.isArray(value)) parts.push(format(key, text))
        else parts.push(`${escape(name)}=${text}`)
      }
      if (items.length) parts.push(format(key, items.join(',')))
    }
    const separator = op === '?' ? '&' : ['/', '.', ';', '&'].includes(op) ? op : ','
    return parts.length ? (op === '+' ? '' : op) + parts.join(separator) : ''
  })
}

export const catalogs = {
  Tools: ['tools/list', 'tools', 'tools/call'],
  Resources: ['resources/list', 'resources', 'resources/read'],
  Templates: ['resources/templates/list', 'resourceTemplates', 'resources/read'],
  Prompts: ['prompts/list', 'prompts', 'prompts/get'],
  Skills: ['skills/list', 'skills', 'skills/get'],
  Events: ['events/list', 'events', 'events/stream']
}

const operations = [
  '', 'server/discover', 'tools/list', 'tools/call', 'resources/list', 'resources/templates/list',
  'resources/read', 'subscriptions/listen', 'events/list', 'events/stream', 'prompts/list',
  'prompts/get', 'completion/complete', 'ping', 'skills/list', 'skills/get'
]

export const permissions = info => info?.effectivePermissions ?? info?.permissions

export function available(info, method, params = {}) {
  if (!method || !operations.includes(method)) return false
  const rights = permissions(info)
  const allowed = Array.isArray(rights) ? rights : rights?.operations
  if (Array.isArray(allowed) && !allowed.some(op => op === method || operations[op] === method)) return false
  if (rights?.[method] === false) return false
  if (method === 'tools/call' && params.name && rights?.tools?.length && !rights.tools.includes(params.name)) return false
  const prefixes = rights?.resourcePrefixes
  const permitted = uri => typeof uri === 'string' && (!prefixes?.length ||
    prefixes.some(prefix => rights.constraints?.length && prefix.startsWith('=') ? uri === prefix.slice(1) : uri.startsWith(prefix)))
  if (['resources/read', 'skills/get'].includes(method) && 'uri' in params && !permitted(params.uri)) return false
  if (method === 'resources/read' && params.uri?.startsWith('skill://') && rights?.skillResources === false) return false
  if (method === 'subscriptions/listen' && params.notifications?.resourceSubscriptions != null) {
    const uris = params.notifications.resourceSubscriptions
    if (!Array.isArray(uris) || !uris.every(permitted)) return false
  }
  const caps = info?.capabilities
  if (!caps || ['server/discover', 'ping'].includes(method)) return true
  const [key] = method.split('/')
  if (key === 'skills') return !!(caps.skills ?? caps.extensions?.['io.modelcontextprotocol/skills'])
  if (key === 'subscriptions') return !!(caps.subscriptions ?? (caps.resources?.subscribe ||
    caps.resources?.listChanged || caps.tools?.listChanged || caps.prompts?.listChanged))
  return !!caps[key]
}

export const safeRead = method => ['server/discover', 'ping', 'resources/read', 'prompts/get',
  'skills/get', ...Object.values(catalogs).map(([method]) => method)].includes(method)

export const denied = error => /BINDING_DENIED|permission[_ ]denied|access[_ ]denied|forbidden|unauthenticated|revoked|launch[_ ](?:closed|expired)|consent[_ ]required|Request failed \(40[13]\)/i.test(String(error))

export async function request(server, method, params, signal) {
  const start = performance.now()
  const entry = { method, params, time: Date.now() }
  try {
    entry.response = await server.request(method, params, { signal })
    entry.status = entry.response?.isError ? 'Error' : 'OK'
  } catch (error) {
    entry.status = method === 'tools/call' && !/BINDING_DENIED/.test(String(error)) ? 'Outcome unknown' : denied(error) ? 'Denied'
      : signal.aborted ? 'Cancelled' : 'Error'
    entry.error = String(error)
  }
  entry.ms = Math.round(performance.now() - start)
  return entry
}

export function frame(message, start, previous) {
  const { method, params } = message
  const event = method.split('/').at(-1)
  const status = params?.truncated ? 'Truncated' : event === 'active' && previous ? 'Reconnected'
    : event === 'error' ? 'Error' : event
  return { method, response: params, status, time: Date.now(), ms: Math.round(performance.now() - start),
    cursor: typeof params?.cursor === 'string' ? params.cursor : undefined }
}

export function links(value) {
  const uris = new Set()
  function visit(input, depth) {
    if (depth > 10 || uris.size >= 50 || !input) return
    if (typeof input === 'string') {
      if (/^[a-z][a-z\d+.-]*:\/\/[^\s"<>]+$/i.test(input)) uris.add(input)
      else if (input.length < 500_000 && /^\s*[\[{]/.test(input)) {
        try { visit(parse(input), depth + 1) } catch { /* Plain text. */ }
      }
    } else if (typeof input === 'object') {
      for (const item of Object.values(input)) visit(item, depth + 1)
    }
  }
  visit(value, 0)
  return [...uris]
}

export function media(value) {
  const items = []
  const blocks = [value?.content, value?.contents, value?.messages].filter(Array.isArray).flat()
  for (const block of blocks) {
    const item = block?.content ?? block
    const { mimeType, data, blob, uri } = item?.resource ?? item ?? {}
    const bytes = data ?? blob
    if (!/^(image\/(png|jpeg|webp|gif)|audio\/(mpeg|wav|ogg))$/.test(mimeType) ||
      typeof bytes !== 'string' || bytes.length > 8_000_000 || !/^[A-Za-z\d+/]+=*$/.test(bytes)) continue
    items.push({ src: `data:${mimeType};base64,${bytes}`, image: mimeType.startsWith('image/'), label: uri || mimeType })
  }
  return items
}
