import test from 'node:test'
import assert from 'node:assert/strict'
import { bytes, call, cover, currentOutline, json, parseRoute, pieces, printLink, routeOf, sizeText, stepsOf } from './src/faktory.js'

const signal = new AbortController().signal
const uri = 'faktory://models'

test('resources must come back under the address and type that was asked for', async () => {
  const server = item => ({ readResource: async () => ({ contents: [item] }) })
  assert.deepEqual(await json(server({ uri, mimeType: 'application/json', text: '{"models":[]}' }), uri, signal), { models: [] })
  await assert.rejects(json(server({ uri: 'faktory://other', mimeType: 'application/json', text: '{}' }), uri, signal))
  await assert.rejects(json(server({ uri, mimeType: 'text/plain', text: '{}' }), uri, signal))
  assert.deepEqual([...await bytes(server({ uri, mimeType: 'model/gltf-binary', blob: 'AQI=' }), uri, 'model/gltf-binary', signal)], [1, 2])
})

test('a refused tool says why', async () => {
  const server = { callTool: async () => ({ isError: true, structuredContent: { error: { message: 'No such model' } } }) }
  await assert.rejects(call(server, 'request.create', {}, signal), /No such model/)
})

const facts = volume => ({ volume_cubic_millimeters: volume, size_millimeters: { x: 107, y: 75.1, z: 37.3 } })
const outputs = [
  { output_id: 'assembly', primary: true, facts: facts(100) }, { output_id: 'exploded', facts: facts(100) },
  { output_id: 'left-leg', facts: facts(20), printable: true },
]
const link = (output_id, mimeType, name) => ({ output_id, mimeType, uri: `${uri}/a/${output_id}/${name}` })

test('an outline puts instructions before drawings and leaves copies out of the pieces', () => {
  const o = currentOutline({
    model: { name: 'A', current_successful_outputs: outputs },
    glb_outputs: outputs.map(o => link(o.output_id, 'model/gltf-binary', 'model.glb')),
    print_outputs: [{ output_id: 'left-leg', uri: 'print' }],
    drawing_outputs: [link('left-leg', 'image/svg+xml', 'd.svg'), link('left-leg', 'image/png', 'd.png')],
    instruction_outputs: [2, 1].map(page => ({ page, mimeType: 'image/png', uri: `p${page}` })),
  })
  assert.deepEqual(o.pages.map(p => p.name), ['Page 1 of 2', 'Page 2 of 2', 'Left leg drawing'])
  assert.deepEqual(pieces(o.outputs).map(p => [p.id, p.print]), [['left-leg', 'print']])
})

test('a cover needs a finished build', () => {
  assert.deepEqual(cover({ id: 'a', render_state: 'PENDING' }), [])
  const [first] = cover({ id: 'a', current_successful_source_revision: 'r', current_successful_outputs: outputs })
  assert.equal(first.uri, `${uri}/a/revisions/r/outputs/assembly/model.glb`)
})

test('steps read as what happened, with the failing line', () => {
  const [ok, bad, now] = stepsOf({ steps: [
    { step: 1, note: 'Tray', state: 'ok', changed: ['case.py'], result: { outputs, sheets: 1 }, models: [{ output_id: 'assembly', uri: 'u' }] },
    { step: 2, note: '', state: 'failed', changed: ['case.py'], result: { error: { message: 'Too round', file: 'case.py', line: 4, excerpt: [{ line: 3, text: 'a' }, { line: 4, text: '  b()' }] } } },
    { step: 3, note: 'Lid', state: 'building' },
  ] })
  assert.equal(ok.more, '107 × 75.1 × 37.3 mm. 1 instruction page. Changed case.py')
  assert.equal(ok.outputs[0].primary, true)
  assert.deepEqual([bad.text, bad.fail, bad.more, bad.code], ['Changed case.py', true, 'Too round', 'case.py, line 4\nb()'])
  assert.equal(now.building, true)
  assert.equal(sizeText([107, 37.3, 75.1]), '107 × 75.1 × 37.3 mm')
})

test('only a signed download page opens', () => {
  assert.equal(printLink({ url: 'https://f.example/print?token=a', filename: 'x' }).url, 'https://f.example/print/save?token=a')
  for (const url of ['http://f.example/print?token=a', 'https://u:p@f.example/print', 'https://f.example/other', 'javascript:alert(1)']) assert.throws(() => printLink({ url }))
})

test('an address keeps the model, version and view', () => {
  for (const at of [
    { id: null, version: null, view: 'Parts' }, { id: 'a-b', version: null, view: 'Parts' },
    { id: 'a-b', version: null, view: 'Bench' }, { id: 'a-b', version: '1.2.0', view: 'Section' }, { id: 'sheets', version: null, view: 'Sheets' },
  ]) assert.deepEqual(parseRoute(routeOf(at)), at)
  assert.equal(routeOf({ id: 'a-b', version: '1.2.0', view: 'Sheets' }), '/models/a-b/releases/1.2.0/sheets')
})

test('old links still open their model, version and sheets', () => {
  assert.deepEqual(parseRoute('/models/a-b/releases/1.2.0/outputs/lid/instructions/3'), { id: 'a-b', version: '1.2.0', view: 'Sheets' })
  assert.deepEqual(parseRoute('/models/a-b/drawing'), { id: 'a-b', version: null, view: 'Sheets' })
  assert.equal(parseRoute('/else').id, null)
})
