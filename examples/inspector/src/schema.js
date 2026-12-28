import { json, parse, variables } from './protocol.js'

export function schemaFor(group, item) {
  const schema = item.inputSchema ?? item.argumentsSchema
  if (group === 'Templates') {
    const names = variables(item.uriTemplate)
    const required = variables(item.uriTemplate.replace(/\{[?&;][^}]+\}/g, ''))
    return {
      type: 'object', required, ...schema,
      properties: Object.fromEntries(names.map(name => [name, schema?.properties?.[name] ?? { type: 'string' }]))
    }
  }
  if (schema) return schema
  if (group === 'Prompts' && Array.isArray(item.arguments)) {
    return {
      type: 'object',
      properties: Object.fromEntries(item.arguments.map(arg => [arg.name, { type: 'string', ...arg }])),
      required: item.arguments.filter(arg => arg.required).map(arg => arg.name)
    }
  }
  return {}
}

export function branches(schema) {
  const options = schema.oneOf ?? schema.anyOf
  if (!Array.isArray(options) || !options.every(option => typeof option?.properties?.action?.const === 'string')) return []
  return options.map(option => ({ name: option.properties.action.const, schema: option }))
}

function resolve(spec, root) {
  if (spec?.$ref?.startsWith('#/$defs/')) spec = root.$defs?.[spec.$ref.slice(8)] ?? spec
  if (Array.isArray(spec?.allOf)) {
    return spec.allOf.reduce((merged, part) => ({
      ...merged, ...part, properties: { ...merged.properties, ...part.properties },
      required: [...(merged.required ?? []), ...(part.required ?? [])]
    }), spec)
  }
  return spec ?? {}
}

export function fields(schema, action) {
  const branch = branches(schema).find(option => option.name === action)?.schema
  const result = []
  function walk(node, path, parentRequired) {
    for (const [name, prop] of Object.entries(node.properties ?? {})) {
      const spec = resolve(prop, schema)
      if (branch && name === 'action' && !path.length) continue
      const keys = [...path, name]
      const required = parentRequired && !!node.required?.includes(name)
      if (keys.length < 4 && spec.properties && Object.keys(spec.properties).length && !spec.oneOf && !spec.anyOf && required) {
        walk(spec, keys, required)
      } else {
        result.push({ keys, name: keys.join('.'), spec, required, options: spec.enum ??
          (Object.hasOwn(spec, 'const') ? [spec.const] : spec.type === 'boolean' ? [true, false] : null) })
      }
    }
  }
  walk(branch ?? schema, [], true)
  return result
}

export function readPath(data, keys) {
  return keys.reduce((value, key) => value && Object.hasOwn(value, key) ? value[key] : undefined, data)
}

function put(data, keys, value) {
  for (const key of keys.slice(0, -1)) {
    if (!Object.hasOwn(data, key)) Object.defineProperty(data, key, { value: {}, enumerable: true })
    data = data[key]
    if (!data || typeof data !== 'object' || Array.isArray(data)) throw Error(`Expected an object at ${key}.`)
  }
  const key = keys.at(-1)
  if (value === undefined) delete data[key]
  else Object.defineProperty(data, key, { value, enumerable: true, configurable: true, writable: true })
}

export function fromForm(values, descriptors, base) {
  const result = parse(json(base))
  descriptors.forEach(({ name, keys, spec, options }, i) => {
    const input = values.get(String(i))
    try {
      const value = !input && readPath(base, keys) !== '' ? undefined
        : spec.type === 'string' && !options ? input : parse(input)
      put(result, keys, value)
    } catch (error) { throw Error(`${name}: ${error.message}`) }
  })
  return result
}

export function validate(schema, values) {
  const options = branches(schema)
  if (options.length && !options.some(option => option.name === values.action)) throw Error('Choose an advertised action.')
  for (const { name, keys, required, spec, options } of fields(schema, values.action)) {
    const value = readPath(values, keys)
    if (value === undefined) {
      if (required) throw Error(`Missing ${name}.`)
      continue
    }
    const type = value === null ? 'null' : Array.isArray(value) ? 'array' : typeof value
    const valid = [spec.type].flat().some(t => !t || t === type ||
      (t === 'integer' && Number.isInteger(value)) || (['integer', 'number'].includes(t) && type === 'bigint'))
    if (!valid || (options && !options.some(option => json(option) === json(value)))) throw Error(`Invalid ${name}.`)
  }
  return values
}

// Only schema-declared field names and action discriminators survive a save.
export function redact(schema, values) {
  const blank = {}
  if (branches(schema).some(option => option.name === values.action)) blank.action = values.action
  for (const { keys } of fields(schema, blank.action)) {
    if (readPath(values, keys) !== undefined) put(blank, keys, null)
  }
  return blank
}
