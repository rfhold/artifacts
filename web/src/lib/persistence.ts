import { createClient } from '@connectrpc/connect'
import { createGrpcWebTransport } from '@connectrpc/connect-web'
import { QueryClient } from '@tanstack/query-core'
import { StorageService, DocumentKind } from '../gen/artifacts/v1/storage_pb'
import { ArtifactService } from '../gen/artifacts/v1/artifact_pb'
import { BridgeService } from '../gen/artifacts/v1/bridge_pb'
import { BuildService } from '../gen/artifacts/v1/build_pb'
import { ConnectionService, type Connection } from '../gen/artifacts/v1/connection_pb'

export { DocumentKind }
const transport = createGrpcWebTransport({ baseUrl: location.origin })
const client = createClient(StorageService, transport)
export const artifacts = createClient(ArtifactService, transport)
export const bridge = createClient(BridgeService, transport)
export const builds = createClient(BuildService, transport)
export const connections = createClient(ConnectionService, transport)
export const queries = new QueryClient({ defaultOptions: { queries: { retry: false } } })

export async function listConnections() {
  const servers: Connection[] = []
  let cursor = ''
  do {
    const page = await connections.listConnections({ cursor })
    servers.push(...page.connections)
    cursor = page.nextCursor
  } while (cursor)
  return servers
}

export function listOrigins() {
  return queries.fetchQuery({
    queryKey: ['origins'],
    queryFn: async () => (await builds.listOrigins({})).origins,
  })
}

type Row = { id: string; revision: number }
export type FileRef = { sha256: string; type: string }

export function listShells() {
  return queries.fetchQuery({
    queryKey: ['shells'],
    staleTime: Infinity,
    queryFn: async () => (await artifacts.listShells({})).shells,
  })
}

export function list<T extends Row>(kind: DocumentKind): Promise<T[]> {
  return queries.fetchQuery({
    queryKey: ['documents', kind],
    queryFn: async () => {
      const { documents } = await client.listDocuments({ kind })
      return documents.map(({ id, revision, json }) => ({ ...JSON.parse(json), id, revision }))
    },
  })
}

export async function write<T extends Row>(kind: DocumentKind, row: T, remove = false) {
  const { id, revision, ...body } = row
  const json = remove ? undefined : JSON.stringify(body)
  const mutation = queries.getMutationCache().build(queries, {
    mutationFn: () => client.writeDocument({ kind, id, expectedRevision: revision, json }),
  })
  await mutation.execute(undefined)
  await queries.invalidateQueries({ queryKey: ['documents', kind] })
}

export async function upload(file: Blob): Promise<FileRef> {
  const { sha256 } = await client.putBlob({ data: new Uint8Array(await file.arrayBuffer()) })
  return { sha256, type: file.type }
}

export function download(ref: FileRef) {
  return queries.fetchQuery({
    queryKey: ['blob', ref.sha256, ref.type],
    staleTime: Infinity,
    queryFn: async () => {
      const { data } = await client.getBlob({ sha256: ref.sha256 })
      return new Blob([new Uint8Array(data)], { type: ref.type })
    },
  })
}
