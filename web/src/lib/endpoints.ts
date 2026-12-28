import type { Version } from './artifacts'

export const uuidPattern = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}'
export const manifestPath = 'artifact.json'
const handler = 'server/hello.js'

export function privateSource(path: string) {
  return path === manifestPath || path.startsWith('server/') || path.startsWith('skills/')
}

export function sourceGroups(files: Version['files'] = []) {
  const manifest = files.find(f => f.path === manifestPath)
  return {
    manifest,
    appFiles: manifest ? files.filter(f => !privateSource(f.path)) : files,
    serverFiles: manifest ? files.filter(f => privateSource(f.path)) : [],
  }
}

export function endpointBinding(id: string) {
  return id === 'self' || id.startsWith('endpoint:')
}

export function endpointUrl(id: string) {
  return `${location.origin}/mcp/${id}`
}

export function reviewManifest(source: string) {
  const manifest = JSON.parse(source)
  if (manifest?.abi !== 1 || (manifest.external !== undefined && typeof manifest.external !== 'boolean')) {
    throw Error('Expected ABI 1 and a boolean external flag.')
  }
  const summary = ['tools', 'resources', 'prompts', 'events', 'skills'].flatMap(key => {
    const items = manifest[key]
    return items?.length ? [`${key}: ${items.map((item: { name: string }) => item.name).join(', ')}`] : []
  })
  return { external: manifest.external === true, summary: summary.join(' · ') }
}

export function canAddServer(version: Version) {
  return !version.files.some(file => privateSource(file.path))
}

export function addServer(version: Version): Version {
  if (!canAddServer(version)) throw Error('The server template conflicts with a file in this version.')
  const manifest = {
    abi: 1,
    external: false,
    tools: [{
      name: 'hello',
      description: 'Return a greeting.',
      inputSchema: {
        type: 'object',
        properties: { name: { type: 'string', maxLength: 100 } },
        additionalProperties: false,
      },
      handler,
    }],
  }
  return {
    ...version,
    files: [
      ...version.files,
      { path: manifestPath, data: JSON.stringify(manifest, null, 2) + '\n' },
      { path: handler, data: `export default async function (ctx, input) {
  return { message: 'Hello, ' + (input.name || 'world') + '!' }
}
` },
    ],
  }
}
