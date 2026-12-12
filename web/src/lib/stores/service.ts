import { createClient } from '@connectrpc/connect'
import { createGrpcWebTransport } from '@connectrpc/connect-web'
import { Cardinality, StoreService, type Store as RemoteStore, type StoreSpecSchema } from '../../gen/artifacts/v1/store_pb'
import type { MessageInitShape } from '@bufbuild/protobuf'
import type { Relationship } from './schema'
import type { Item, Store } from './storage'

export const service = createClient(StoreService, createGrpcWebTransport({ baseUrl: location.origin }))

const cardinalities: Record<Relationship['cardinality'], Cardinality> = {
  'one-to-one': Cardinality.ONE_TO_ONE,
  'many-to-one': Cardinality.MANY_TO_ONE,
  'one-to-many': Cardinality.ONE_TO_MANY,
  'many-to-many': Cardinality.MANY_TO_MANY,
}

export function spec({ name, kind, schema }: Store): MessageInitShape<typeof StoreSpecSchema> {
  if (kind === 'objects') return { name, kind: { case: 'objects', value: {} } }
  const value = {
    collections: schema?.collections.map(({ name, schema, indexedFields }) =>
      ({ name, schemaJson: JSON.stringify(schema), indexedFields })),
    relationships: schema?.relationships.map(r => ({ ...r, cardinality: cardinalities[r.cardinality] })),
  }
  return { name, kind: { case: 'relational', value } }
}

export function fromStore({ id, revision, spec }: RemoteStore): Store {
  if (!spec?.kind.case) throw new Error('Missing store specification.')
  const base = { id, revision: Number(revision), name: spec.name, items: [] }
  if (spec.kind.case === 'objects') return { ...base, kind: 'objects' }
  const { collections, relationships } = spec.kind.value
  return {
    ...base,
    kind: 'relational',
    schema: {
      collections: collections.map(({ name, schemaJson, indexedFields }) =>
        ({ name, schema: JSON.parse(schemaJson), indexedFields })),
      relationships: relationships.map(({ name, fromCollection, fromField, toCollection, cardinality, inverse }) => {
        const kind = (Object.keys(cardinalities) as Relationship['cardinality'][]).find(k => cardinalities[k] === cardinality)
        if (!kind) throw new Error('Invalid relationship cardinality.')
        return { name, fromCollection, fromField, toCollection, cardinality: kind, inverse }
      }),
    },
  }
}

export async function pages<T>(fetch: (cursor: string) => Promise<{ rows: T[]; nextCursor: string }>) {
  const items: T[] = []
  let cursor = ''
  do {
    const { rows, nextCursor } = await fetch(cursor)
    items.push(...rows)
    cursor = nextCursor
  } while (cursor)
  return items
}

export async function listItems({ id: storeId, kind, schema }: Store): Promise<Item[]> {
  if (kind === 'objects') {
    return pages(async cursor => {
      const { objects, nextCursor } = await service.listObjects({ storeId, cursor })
      const rows = objects.map(({ key, revision }) => {
        if (!key) throw new Error('Missing object key.')
        return { path: key.key, revision, data: { key, revision } }
      })
      return { rows, nextCursor }
    })
  }
  const groups = await Promise.all((schema?.collections ?? []).map(({ name: collection }) =>
    pages(async cursor => {
      const { records, nextCursor } = await service.findRecords({ storeId, collection, cursor })
      const rows = records.map(({ key, revision, fieldsJson }) => {
        if (!key) throw new Error('Missing record key.')
        return { path: `${collection}/${key.id}`, revision, data: fieldsJson }
      })
      return { rows, nextCursor }
    })))
  return groups.flat()
}
