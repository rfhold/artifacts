import { DocumentKind, list, upload, write, type FileRef } from '../persistence'
import type { Schema } from './schema'

export type Item = { path: string; data: string | Blob | FileRef }
export type Store = {
  id: string
  name: string
  kind: 'objects' | 'relational'
  items: Item[]
  revision: number
  schema?: Schema
}

export async function storeFile(item: Item): Promise<Item> {
  if (item.data instanceof Blob) return { ...item, data: await upload(item.data) }
  if (typeof item.data === 'string') return { ...item, data: await upload(new Blob([item.data])) }
  return item
}

export function load() {
  return list<Store>(DocumentKind.STORE)
}

export async function commit(store: Store, remove = false) {
  const items = store.kind === 'objects' ? await Promise.all(store.items.map(storeFile)) : store.items
  await write(DocumentKind.STORE, { ...store, items }, remove)
  return load()
}
