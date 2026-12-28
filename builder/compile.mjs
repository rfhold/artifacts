import { lstat, readFile, readdir, realpath } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { extname, join, posix } from 'node:path'

const workspace = await realpath(process.argv[2])
const { shellId, root, modules } = JSON.parse(await readFile(join(workspace, 'input.json'), 'utf8'))
const solid = shellId === 'solid-v0'
if (!solid && shellId !== 'svelte-v0') throw new Error(`Unknown shell: ${shellId}`)
if (!Object.hasOwn(modules, root) || modules[root].shellId !== shellId) throw new Error('Invalid root')
const entryPattern = solid ? /\.[jt]sx$/ : /\.svelte$/
const library = /\.[jt]s$/.test(modules[root].entry)
if (!library && !entryPattern.test(modules[root].entry)) throw new Error(`Invalid entry for ${shellId}`)

const shell = await realpath(join(process.argv[3], shellId))
const bridge = join(shell, '../bridge/index.mjs')
process.chdir(shell)
const require = createRequire(join(shell, 'package.json'))
const { build } = require('vite')
const svelte = require('@sveltejs/vite-plugin-svelte').svelte({
  configFile: false,
  emitCss: false,
  ...(solid && { exclude: /\/\.artifacts\// }),
})
const framework = solid && require('vite-plugin-solid')({ babel: { inputSourceMap: false } })
const main = join(shell, solid ? 'main.tsx' : 'main.ts')
const starter = solid ? './App' : './App.svelte'
const dot = new Map(['dot', 'controls', 'charts', 'time', 'media', 'feedback', 'spatial',
  'motion', 'input', 'layout', 'dots'].map(name => [`shell:${name}`,
  solid && ['controls', 'charts', 'time'].includes(name)
    ? join(shell, `${name}.tsx`) : require.resolve(`@artifacts/dot/${name}`)]))
const runtime = solid
  ? /^solid-js(?:\/(?:web|store|universal|h))?$/
  : /^svelte(?:\/(?:internal\/[a-z-]+(?:\/[a-z-]+)?|store|transition|motion|animate|easing|reactivity|events|attachments))?$/

// Only the loader sees workspace paths. Framework plugins see synthetic filenames
// under the trusted shell, so config discovery cannot reach artifact files.
const trees = new Map()
const loaded = new Map()
const directory = join(workspace, 'modules')
if (!(await lstat(directory)).isDirectory()) throw new Error('Invalid modules directory')
for (const key of Object.keys(modules)) {
  if (!/^[\w-]+$/.test(key)) throw new Error(`Invalid module: ${key}`)
  const base = join(directory, key)
  if (!(await lstat(base)).isDirectory()) throw new Error(`Invalid module directory: ${key}`)
  const files = new Set()
  for (const file of await readdir(base, { recursive: true, withFileTypes: true })) {
    if (file.isDirectory()) continue
    if (!file.isFile()) throw new Error(`Invalid module file: ${file.name}`)
    files.add(posix.relative(base, join(file.parentPath, file.name)))
  }
  trees.set(key, files)
}

const extensions = ['.ts', '.js', '.tsx', '.jsx', '.svelte', '.json']
const media = { '.svg': 'image/svg+xml', '.png': 'image/png', '.jpg': 'image/jpeg', '.jpeg': 'image/jpeg', '.gif': 'image/gif', '.webp': 'image/webp' }

function resolveFile(key, path, relative = false) {
  const files = trees.get(key)
  const candidates = relative
    ? [path, ...extensions.map(ext => path + ext), ...extensions.map(ext => `${path}/index${ext}`)]
    : [path]
  const file = candidates.find(candidate => files?.has(candidate))
  if (!file || /[?#\\\0]/.test(file)) throw new Error(`Missing or invalid file: ${key}/${path}`)
  const ext = extname(file)
  if (modules[key].shellId !== shellId && !['.js', '.ts'].includes(ext)) {
    throw new Error(`Cross-shell imports require plain JS or TS: ${file}`)
  }
  if (!extensions.includes(ext) && ext !== '.css' && !Object.hasOwn(media, ext)) {
    throw new Error(`Unsupported file: ${file}`)
  }
  const id = join(shell, '.artifacts', key, extensions.includes(ext) ? 'source' : 'assets', file)
    + (extensions.includes(ext) ? '' : '.js')
  loaded.set(id, { key, file, ext })
  return id
}

function resolveArtifact(key, source) {
  const [alias, ...parts] = source.slice('artifact:'.length).split('/')
  const imports = modules[key].imports
  if (!Object.hasOwn(imports, alias) || !trees.has(imports[alias])) {
    throw new Error(`Unknown artifact import: ${source}`)
  }
  const target = imports[alias]
  const { exports, entry } = modules[target]
  const subpath = parts.length ? parts.join('/') : '.'
  if (Object.hasOwn(exports, subpath)) return resolveFile(target, exports[subpath])
  if (!parts.length) return resolveFile(target, entry)
  throw new Error(`Missing artifact export: ${source}`)
}

const graph = {
  name: 'artifact-graph',
  enforce: 'pre',
  configResolved(config) {
    // These Vite transforms scan or load files without using resolveId.
    const disabled = [
      'vite:worker-import-meta-url',
      'vite:asset-import-meta-url',
      'vite:dynamic-import-vars',
      'vite:import-glob',
    ]
    for (const name of disabled) {
      if (!config.plugins.some(plugin => plugin.name === name)) {
        throw new Error(`Review Vite filesystem transforms: missing ${name}`)
      }
    }
    config.plugins = config.plugins.filter(plugin => !disabled.includes(plugin.name))
  },
  resolveId(source, importer) {
    if (importer === main && source === starter) return resolveFile(root, modules[root].entry)
    const owner = loaded.get(importer)
    if (!owner) return
    if (source === '\0vite/preload-helper.js') return
    if (source === 'shell:bridge') return bridge
    if (['shell:intents', 'shell:live', 'shell:session'].includes(source)) return '\0' + source
    if (dot.has(source)) return dot.get(source)
    if (source === 'shell:navigation') return join(shell, '../bridge/navigation.mjs')
    if (source === 'shell:context') return join(shell, '../bridge/context.mjs')
    if (source === 'shell:editor') return join(shell, solid ? 'editor.tsx' : 'editor.ts')
    if (source === 'shell:geometry') return require.resolve('@artifacts/geometry')
    if (source === 'shell:pdf') return require.resolve('@artifacts/pdf')
    if (source === 'shell:config') return '\0shell:config'
    if (source.startsWith('artifact:')) return resolveArtifact(owner.key, source)
    if (source.startsWith('./') || source.startsWith('../')) {
      return resolveFile(owner.key, posix.join(posix.dirname(owner.file), source), true)
    }
    if (modules[owner.key].shellId === shellId && runtime.test(source)) return
    throw new Error(`Unsupported import in ${owner.file}: ${source}`)
  },
  async load(id) {
    if (id === '\0shell:intents') return `export { intents } from ${JSON.stringify(bridge)}`
    if (id === '\0shell:session') return `export { session } from ${JSON.stringify(bridge)}`
    if (id === '\0shell:live') {
      return `import { mcp } from ${JSON.stringify(bridge)}
        import { createLive } from ${JSON.stringify(require.resolve('@artifacts/dot/live'))}
        export const live = createLive(mcp)
        export const resource = live.resource`
    }
    if (id === '\0shell:config') {
      const json = JSON.stringify(modules[root].config ?? {})
      return `export const config = JSON.parse(${JSON.stringify(json)})`
    }
    if (library && id === main) {
      return `import * as library from "${starter}"
        const title = document.createElement('h1')
        title.textContent = 'Library exports'
        const list = document.createElement('pre')
        list.textContent = Object.keys(library).sort().join('\\n') || 'No exports'
        document.body.replaceChildren(title, list)`
    }
    const item = loaded.get(id)
    if (!item) return
    const { key, file, ext } = item
    const bytes = await readFile(join(directory, key, file))
    if (media[ext]) return `export default "data:${media[ext]};base64,${bytes.toString('base64')}"`
    const text = bytes.toString('utf8')
    if (ext === '.css') {
      return `const style = document.createElement('style')
        style.textContent = ${JSON.stringify(text)}
        document.head.append(style)`
    }
    return text
  },
}

const checkImports = {
  name: 'artifact-import-check',
  enforce: 'post',
  transform(code, id) {
    if (!loaded.has(id) || !code.includes('import')) return
    const pending = [this.parse(code)]
    while (pending.length) {
      const node = pending.pop()
      if (node.type === 'ImportExpression' && node.source.type !== 'Literal'
          && !(node.source.type === 'TemplateLiteral' && node.source.expressions.length === 0)) {
        this.error('Dynamic imports require a literal module path', node.start)
      }
      if (node.type === 'MemberExpression' && node.object.type === 'MetaProperty'
          && node.object.meta.name === 'import' && node.property.name === 'glob') {
        this.error('import.meta.glob is unavailable in artifacts', node.start)
      }
      for (const child of Object.values(node)) {
        if (child && typeof child === 'object') pending.push(child)
      }
    }
  },
}

await build({
  root: shell,
  base: './',
  configFile: false,
  envDir: false,
  publicDir: false,
  plugins: [graph, framework, svelte, checkImports],
  build: { outDir: join(workspace, 'dist'), emptyOutDir: false },
})
