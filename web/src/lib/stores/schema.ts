import Ajv from 'ajv'
import type { Item, Store } from './storage'

export const types = ['string', 'number', 'integer', 'boolean', 'object', 'array', 'null']
export type Field = {
  uniqueItems?: boolean
  type?: string | string[]
  properties?: Record<string, Field>
  required?: string[]
  items?: Field
  enum?: unknown[]
  additionalProperties?: boolean | Field
}
export type Collection = { name: string; schema: Field; indexedFields: string[] }
export const cardinalities = ['many-to-one', 'one-to-one', 'one-to-many', 'many-to-many'] as const
export type Relationship = {
  name: string
  fromCollection: string
  fromField: string
  toCollection: string
  cardinality: typeof cardinalities[number]
  inverse?: string
}
export type Schema = { collections: Collection[]; relationships: Relationship[] }

export function inverseName(r: Relationship) {
  return r.inverse || `${r.fromCollection}.${r.name}`
}

export function referenceField(cardinality: Relationship['cardinality']): Field {
  return cardinality.endsWith('-many')
    ? { type: 'array', items: { type: 'string' }, uniqueItems: true }
    : { type: 'string' }
}

export function collection(name = ''): Collection {
  return { name, schema: { type: 'object', properties: {}, additionalProperties: false }, indexedFields: [] }
}

export function schemaFor(store: Store): Schema {
  if (store.schema) return store.schema
  const collections = new Map<string, Collection>()
  for (const item of store.items) {
    if (typeof item.data !== 'string') continue
    const name = item.path.split('/')[0]
    const entry = collections.get(name) ?? collection(name)
    collections.set(name, entry)
    const properties = entry.schema.properties!
    for (const [key, value] of Object.entries(JSON.parse(item.data))) {
      const type = value === null ? 'null' : Array.isArray(value) ? 'array' : typeof value
      const mixed = Object.hasOwn(properties, key) && properties[key].type !== type
      entry.schema.properties = { ...entry.schema.properties, [key]: mixed ? {} : { type } }
    }
  }
  return { collections: [...collections.values()], relationships: [] }
}

function unique(names: string[], label: string) {
  if (names.some(n => typeof n !== 'string' || !n.trim() || n.trim() !== n || n.includes('/') || n === '.' || n === '..'))
    throw new Error(`Use a nonempty ${label} name without slashes or surrounding spaces.`)
  if (new Set(names).size !== names.length) throw new Error(`Duplicate ${label} name.`)
}

export function validate(schema: Schema, items: Item[]) {
  const ajv = new Ajv({ strict: false, ownProperties: true, addUsedSchema: false })
  const { collections, relationships } = schema
  if (!Array.isArray(collections) || !Array.isArray(relationships) || 'relations' in schema)
    throw new Error('Expected collections and relationships arrays.')
  unique(collections.map(c => c.name), 'collection')
  unique(relationships.map(r => r.name), 'relationship')
  for (const r of relationships) {
    if (!collections.some(c => c.name === r.fromCollection) || !collections.some(c => c.name === r.toCollection))
      throw new Error(`${r.name}: choose existing source and target collections.`)
    if (!cardinalities.includes(r.cardinality)) throw new Error(`${r.name}: invalid cardinality.`)
  }
  const paths = new Set(items.map(i => i.path))
  const seen = new Set<string>()
  const validators = new Map(collections.map(c => {
    if (c.schema?.type !== 'object') throw new Error(`${c.name}: schema must have an object root.`)
    if (!Array.isArray(c.indexedFields) || c.indexedFields.some(k => !Object.hasOwn(c.schema.properties ?? {}, k)))
      throw new Error(`${c.name}: indexes must refer to defined fields.`)
    unique(c.indexedFields, 'index')
    if ('$async' in c.schema) throw new Error('Async schemas are not supported.')
    const refs = relationships.filter(r => r.fromCollection === c.name)
    unique(relationships.filter(r => r.toCollection === c.name).map(inverseName), 'inverse')
    const sources = new Set<string>()
    for (const [name, field] of Object.entries(c.schema.properties ?? {})) {
      if (Object.hasOwn(field, 'x-reference') || Object.hasOwn(field, 'x-uniqueTarget'))
        throw new Error(`${c.name}.${name}: declare references in relationships.`)
    }
    for (const r of refs) {
      const field = c.schema.properties?.[r.fromField]
      if (typeof r.fromField !== 'string' || !field || sources.has(r.fromField))
        throw new Error(`${r.name}: select a distinct source field.`)
      sources.add(r.fromField)
      const many = r.cardinality.endsWith('-many')
      if (many ? field.type !== 'array' || field.items?.type !== 'string' : field.type !== 'string')
        throw new Error(`${r.name}: ${c.name}.${r.fromField} must be ${many ? 'an array of strings' : 'a string'}.`)
    }
    return [c.name, { check: ajv.compile(c.schema), refs }]
  }))
  for (const item of items) {
    const source = item.path.split('/')[0]
    const validator = validators.get(source)
    if (!validator) throw new Error(`${item.path}: collection still contains records.`)
    const { check, refs } = validator
    const data = JSON.parse(String(item.data))
    if (!check(data))
      throw new Error(`${item.path}: ${ajv.errorsText(check.errors, { dataVar: 'fields' })}`)
    for (const { fromField: name, toCollection, cardinality } of refs) {
      if (!Object.hasOwn(data, name)) continue
      const value = data[name]
      const ids = Array.isArray(value) ? value : [value]
      if (new Set(ids).size !== ids.length) throw new Error(`${item.path}.${name}: duplicate reference.`)
      for (const id of ids) {
        const target = `${toCollection}/${id}`
        if (!paths.has(target)) throw new Error(`${item.path}.${name} references missing record ${target}.`)
        const key = JSON.stringify([source, name, id])
        if (cardinality.startsWith('one-') && seen.has(key)) throw new Error(`${source}.${name}: ${target} is already referenced.`)
        seen.add(key)
      }
    }
  }
}
