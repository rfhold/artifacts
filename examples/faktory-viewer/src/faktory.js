/* What Faktory says, in the words and shapes the views use. */
export const ROOT = 'faktory://models'
const path = id => `${ROOT}/${encodeURIComponent(id)}`

async function content(server, uri, mimeType, signal) {
  const result = await server.readResource({ uri }, { signal })
  const item = result.contents?.find(item => item.uri === uri && item.mimeType === mimeType)
  if (!item) throw Error('Missing content')
  return item
}
export const json = async (server, uri, signal) => JSON.parse((await content(server, uri, 'application/json', signal)).text)
export async function bytes(server, uri, mimeType, signal) {
  const { blob } = await content(server, uri, mimeType, signal)
  return Uint8Array.fromBase64 ? Uint8Array.fromBase64(blob) : Uint8Array.from(atob(blob), c => c.charCodeAt(0))
}
export const image = async (server, uri, signal) => `data:image/png;base64,${(await content(server, uri, 'image/png', signal)).blob}`
export async function call(server, name, args, signal) {
  const result = await server.callTool({ name, arguments: args }, { signal })
  if (result.isError) throw Error(result.structuredContent?.error?.message ?? result.content?.[0]?.text ?? 'Faktory refused')
  return result.structuredContent ?? JSON.parse(result.content?.[0]?.text ?? '{}')
}

export const label = id => { const text = String(id).replace(/[-_\s]+/g, ' ').trim(); return text.charAt(0).toUpperCase() + text.slice(1) }
export const plural = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`
export const mm = v => v >= 100 ? String(Math.round(v)) : v.toFixed(1)
/* GLB axes are x, up, y. People read width, depth, height. */
export const sizeText = ([w, h, d]) => `${[w, d, h].map(mm).join(' × ')} mm`

const volume = output => output.facts?.volume_cubic_millimeters
function outline(name, outputs, links) {
  const at = (list, id, type) => list?.find(item => item.output_id === id && (!type || item.mimeType === type))?.uri
  const first = outputs.find(o => o.primary) ?? outputs[0]
  const pages = [
    ...(links.instruction_outputs ?? []).filter(i => i.mimeType === 'image/png').sort((a, b) => (a.page ?? 1) - (b.page ?? 1))
      .map((i, n, all) => ({ uri: i.uri, name: all.length > 1 ? `Page ${n + 1} of ${all.length}` : 'Instructions' })),
    ...(links.drawing_outputs ?? []).filter(i => i.mimeType === 'image/png')
      .map(i => ({ uri: i.uri, drawing: true, name: i.output_id === first?.output_id ? 'Drawing' : `${label(i.output_id)} drawing` })),
  ]
  return {
    name, pages, pdf: links.instruction_pdf?.uri ?? null, printSet: links.print_set_uri ?? null,
    outputs: outputs.map(o => ({ id: o.output_id, primary: o === first, volume: volume(o), uri: at(links.glb_outputs, o.output_id), print: at(links.print_outputs, o.output_id) ?? null })).filter(o => o.uri),
  }
}
export const currentOutline = detail => outline(detail.model.name, detail.model.current_successful_outputs ?? [], detail)
export const releaseOutline = (name, release) => outline(name, release.glb_outputs ?? [], release)
export const detailUri = path
export const releasesUri = id => `${path(id)}/releases`
export const releaseUri = (id, version) => `${path(id)}/releases/${version}/outputs`
export const workUri = id => `${path(id)}/work`
export const requestsUri = id => `${path(id)}/requests`

/* The picture of a listed model, without reading all its details first. */
export function cover(model) {
  const first = model.current_successful_outputs?.find(o => o.primary) ?? model.current_successful_outputs?.[0]
  if (!first || !model.current_successful_source_revision) return []
  return model.current_successful_outputs.map(o => ({ id: o.output_id, primary: o === first, volume: volume(o), uri: `${path(model.id)}/revisions/${model.current_successful_source_revision}/outputs/${encodeURIComponent(o.output_id)}/model.glb` }))
}
/* Outputs that can be a piece of the whole: exploded and opened copies hold as much or more material. */
export function pieces(outputs) {
  const whole = outputs.find(o => o.primary)
  return outputs.filter(o => o !== whole && !(whole?.volume && o.volume >= whole.volume * .98)).slice(0, 12)
}

const excerpt = (rows, line) => rows?.find(row => row.line === line)?.text.trim()
export function stepsOf(work) {
  return (work?.steps ?? []).map(step => {
    const outputs = step.result?.outputs ?? [], first = outputs.find(o => o.primary) ?? outputs[0], error = step.result?.error ?? (step.state === 'failed' ? {} : null)
    const size = first?.facts?.size_millimeters, files = (step.changed ?? []).filter(Boolean)
    const base = { id: step.step, at: step.at, state: step.state, text: step.note || (files.length ? `Changed ${files[0]}` : `Change ${step.step}`) }
    if (error) return { ...base, fail: true, more: error.message || 'The build failed.', code: [error.file && `${error.file}${error.line ? `, line ${error.line}` : ''}`, excerpt(error.excerpt, error.line)].filter(Boolean).join('\n') }
    return {
      ...base, building: step.state === 'building',
      outputs: (step.models ?? []).map(m => { const o = outputs.find(o => o.output_id === m.output_id); return { id: m.output_id, uri: m.uri, primary: m.output_id === first?.output_id, volume: o && volume(o) } }),
      more: step.state === 'building' ? 'Building now' : [size && `${mm(size.x)} × ${mm(size.y)} × ${mm(size.z)} mm`, step.result?.sheets ? plural(step.result.sheets, 'instruction page') : '', files.length ? `Changed ${files.slice(0, 3).join(', ')}` : ''].filter(Boolean).join('. '),
    }
  })
}

/* Only a signed download page on a safe address may open. */
export function printLink({ url, filename }) {
  const target = new URL(url), local = ['127.0.0.1', 'localhost', '[::1]'].includes(target.hostname)
  if (target.username || target.password || target.pathname !== '/print' || !(target.protocol === 'https:' || local && target.protocol === 'http:')) throw Error('Unexpected link')
  target.pathname = '/print/save'
  return { url: target.href, filename: String(filename) }
}

/* Old links to a model, a version or its sheets still work. */
/* /models/{id}[/releases/{version}][/{view}]. Older links that name an output, drawing or page still open. */
export function parseRoute(route) {
  const m = route.match(/^\/models\/([a-z0-9-]+)(?:\/releases\/(\d+\.\d+\.\d+))?(?:\/outputs\/[a-z0-9-]+)?(?:\/(bench|section|sheets|(?:drawing|instructions)(?:\/\d+)?))?\/?$/)
  if (!m) return { id: null, version: null, view: 'Parts' }
  return { id: m[1], version: m[2] ?? null, view: !m[3] ? 'Parts' : { bench: 'Bench', section: 'Section' }[m[3]] ?? 'Sheets' }
}
export function routeOf({ id, version, view }) {
  return id ? `/models/${id}${version ? `/releases/${version}` : ''}${view === 'Parts' ? '' : `/${view.toLowerCase()}`}` : '/'
}
