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
    for (const spec of specs.split(',')) {
      const key = name(spec)
      const value = values.get(key)
      if (!value) continue
      const length = Number(spec.split(':')[1])
      const text = length ? [...value].slice(0, length).join('') : value
      const prefix = [';', '?', '&'].includes(op) ? `${key}=` : ''
      parts.push(prefix + encode(text, op === '+' || op === '#'))
    }
    const separator = op === '?' ? '&' : ['/', '.', ';', '&'].includes(op) ? op : ','
    return parts.length ? (op === '+' ? '' : op) + parts.join(separator) : ''
  })
}
