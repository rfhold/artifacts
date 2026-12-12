import { DocumentKind, list, write } from './persistence'
import { storeFile, type Item } from './stores/storage'

export type ServerBinding = {
  alias: string
  connectionId: string
  operations: number[]
  tools?: string[]
  resourcePrefixes?: string[]
}

type Metadata = {
  appearance?: { pageTitle?: string; icon?: string; themeColor?: string; backgroundColor?: string }
  config?: Record<string, unknown>
  bindings?: ServerBinding[]
  title: string
  shellId: string
  pwa?: { enabled: boolean; name: string; shortName?: string; icon?: string; themeColor?: string; display?: string }
  entry: string
  imports?: Record<string, { artifactId: string; version: number }>
  exports?: Record<string, string>
}
export type Version = Metadata & { files: Item[]; saved: number }
export type Artifact = { id: string; versions: Version[]; promoted?: number; revision: number; originId?: string }

export function initialVersion(fields: Metadata, source: string): Version {
  return { ...fields, files: [{ path: fields.entry, data: source }], saved: Date.now() }
}

export function loadArtifacts() {
  return list<Artifact>(DocumentKind.ARTIFACT)
}

export async function persist(previous?: Artifact, next?: Artifact): Promise<Artifact[]> {
  if (next) {
    const versions = next.versions.slice()
    if (versions.length !== previous?.versions.length) {
      const latest = versions.at(-1)!
      versions[versions.length - 1] = { ...latest, files: await Promise.all(latest.files.map(storeFile)) }
    }
    await write(DocumentKind.ARTIFACT, { ...next, versions })
  } else if (previous) {
    await write(DocumentKind.ARTIFACT, previous, true)
  }
  return loadArtifacts()
}
