import { DocumentKind, list, write } from './persistence'
import { storeFile, type Item } from './stores/storage'

export type ServerBinding = {
  alias: string
  connectionId: string
  operations: number[]
  tools?: string[]
  resourcePrefixes?: string[]
  constraints?: string[]
}

export type Requirements = Record<string, {
  kind: 'relational' | 'objects'
  collections?: string[]
  access: ('create' | 'read' | 'update')[]
}>

type Pin = {
  artifactId: string
  version: number
  requirements?: Requirements
  bindings?: Record<string, string>
}

export function parseRequirements(text: string): Requirements {
  let requirements: Requirements
  try {
    requirements = JSON.parse(text)
  } catch {
    throw Error('Store requirements must be valid JSON.')
  }
  if (!requirements || typeof requirements !== 'object' || Array.isArray(requirements))
    throw Error('Store requirements must be a JSON object keyed by slot.')
  for (const [slot, spec] of Object.entries(requirements)) {
    if (!/^[a-zA-Z0-9_-]+$/.test(slot))
      throw Error('Use only letters, digits, underscores and hyphens in store slots.')
    if (!spec || !['relational', 'objects'].includes(spec.kind) ||
        Object.keys(spec).some(key => !['kind', 'collections', 'access'].includes(key)))
      throw Error(`${slot}: specify a relational or objects store, access and applicable collections.`)
    const { access, collections = [] } = spec
    if (!Array.isArray(access) || !access.length || new Set(access).size !== access.length ||
        access.some(op => !['create', 'read', 'update'].includes(op)))
      throw Error(`${slot}: list one or more distinct permissions: create, read, update.`)
    if (!Array.isArray(collections) || new Set(collections).size !== collections.length ||
        collections.some(name => typeof name !== 'string' || !name.trim() || name.trim() !== name || name.includes('/')) ||
        (spec.kind === 'relational') !== !!collections.length)
      throw Error(`${slot}: list distinct collection names for relational stores only.`)
  }
  return requirements
}

type Metadata = {
  access?: { purposes: Record<string, string>; publicAccess: string[] }
  appearance?: { pageTitle?: string; icon?: string; themeColor?: string; backgroundColor?: string }
  config?: Record<string, unknown>
  bindings?: ServerBinding[]
  title: string
  shellId: string
  pwa?: { enabled: boolean; notifications?: boolean; name: string; shortName?: string; icon?: string; themeColor?: string; display?: string }
  entry: string
  requirements?: Requirements
  imports?: Record<string, Pin>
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
