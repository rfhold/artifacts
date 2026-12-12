import { download, upload, type FileRef } from '../persistence'
import { fromStore, listItems, pages, service, spec } from './service'
import type { Schema } from './schema'

type ObjectRef = { key: { storeId: string; key: string }; revision: string }
export type Item = { path: string; data: string | Blob | FileRef | ObjectRef; revision?: string }
export type Store = {
  id: string
  name: string
  kind: 'objects' | 'relational'
  items: Item[]
  revision: number
  schema?: Schema
  loadedItems?: readonly Item[]
}

export async function storeFile(item: Item): Promise<Item> {
  if (item.data instanceof Blob) return { ...item, data: await upload(item.data) }
  if (typeof item.data === 'string') return { ...item, data: await upload(new Blob([item.data])) }
  if ('sha256' in item.data) return item
  throw new Error('Expected an artifact file.')
}

export async function readFile(ref: FileRef | ObjectRef) {
  if ('sha256' in ref) return download(ref)
  const { data, object } = await service.readObject(ref)
  return new Blob([new Uint8Array(data)], { type: object?.contentType })
}

export function load() {
  return pages(async cursor => {
    const { stores, nextCursor } = await service.listStores({ cursor })
    return { rows: stores.map(fromStore), nextCursor }
  })
}

export async function loadItems(store: Store): Promise<Store> {
  if (store.loadedItems) return store
  const items = await listItems(store)
  return { ...store, items, loadedItems: items }
}

async function writeItem(store: Store, old?: Item, next?: Item) {
  const storeId = store.id
  const expectedRevision = old?.revision
  if (old && !expectedRevision) throw new Error('Missing item revision.')
  const path = old?.path ?? next!.path
  if (store.kind === 'relational') {
    const [collection, id] = path.split('/')
    const key = { collection, id }
    if (next) {
      if (next.path !== path || typeof next.data !== 'string') throw new Error('Invalid record edit.')
      await service.writeBatch({ storeId, mutations: [{ action: {
        case: 'put', value: { key, fieldsJson: next.data, expectedRevision },
      } }] })
    } else {
      await service.writeBatch({ storeId, mutations: [{ action: {
        case: 'delete', value: { key, expectedRevision: expectedRevision! },
      } }] })
    }
    return
  }
  const key = { storeId, key: path }
  if (!next) {
    await service.deleteObject({ key, expectedRevision: expectedRevision! })
    return
  }
  const file = typeof next.data === 'string' ? new Blob([next.data], { type: 'text/plain' }) : next.data
  if (!(file instanceof Blob)) throw new Error('Expected file contents.')
  const data = new Uint8Array(await file.arrayBuffer())
  if (next.path !== path) {
    const previous = await service.readObject({ key, revision: expectedRevision })
    const type = previous.object?.contentType.toLowerCase() || 'application/octet-stream'
    if (type !== (file.type || 'application/octet-stream') || data.length !== previous.data.length ||
        data.some((byte, i) => byte !== previous.data[i]))
      throw new Error('Save file changes before renaming.')
    await service.moveObject({ key, destination: next.path, expectedRevision: expectedRevision! })
  } else {
    await service.putObject({ key, data, contentType: file.type, expectedRevision })
  }
}

export async function commit(store: Store, remove = false) {
  const { id, revision } = store
  const expectedRevision = String(revision)
  if (remove) {
    await service.deleteStore({ id, expectedRevision })
    return load()
  }
  if (!revision) {
    const result = await service.createStore({ spec: spec(store) })
    if (!result.store) throw new Error('Missing created store.')
    store.id = result.store.id
  } else {
    // Explorer edits replace one item and retain all other item references.
    const before = store.loadedItems
    if (!before) throw new Error('Load store contents before saving.')
    if (before === store.items) {
      await service.updateStore({ id, expectedRevision, spec: spec(store) })
    } else {
      const retained = new Set(store.items)
      const prior = new Set(before)
      const removed = before.filter(item => !retained.has(item))
      const added = store.items.filter(item => !prior.has(item))
      if (removed.length > 1 || added.length > 1) throw new Error('Save one item at a time.')
      if (removed.length || added.length) await writeItem(store, removed[0], added[0])
    }
  }
  const stores = await load()
  const index = stores.findIndex(s => s.id === store.id)
  if (index >= 0) stores[index] = await loadItems(stores[index])
  return stores
}
