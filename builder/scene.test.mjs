import test from 'node:test'
import assert from 'node:assert/strict'
import { boxOf, footprint, pullApart, readParts, sameShape, splitParts } from '../shells/svelte-v0/node_modules/@artifacts/geometry/scene.js'

const CORNERS = [0, 1, 3, 0, 3, 2, 4, 6, 7, 4, 7, 5, 0, 4, 5, 0, 5, 1, 2, 3, 7, 2, 7, 6, 0, 2, 6, 0, 6, 4, 1, 5, 7, 1, 7, 3]
const box = ([x, y, z], [w, h, d]) => CORNERS.flatMap(c => [x + (c & 4 ? w : 0), y + (c & 2 ? h : 0), z + (c & 1 ? d : 0)])
function glb(nodes) {
  const data = nodes.map(([, position]) => Buffer.from(new Float32Array(position).buffer)), bin = Buffer.concat(data)
  let at = 0
  const json = {
    asset: { version: '2.0' }, scene: 0, scenes: [{ nodes: nodes.map((_, i) => i) }], nodes: nodes.map(([name], mesh) => ({ name, mesh })), buffers: [{ byteLength: bin.length }],
    bufferViews: data.map(d => ({ buffer: 0, byteOffset: (at += d.length) - d.length, byteLength: d.length })),
    accessors: nodes.map(([, p], i) => ({ bufferView: i, componentType: 5126, count: p.length / 3, type: 'VEC3', min: [0, 0, 0], max: [1, 1, 1] })),
    meshes: nodes.map((_, i) => ({ primitives: [{ attributes: { POSITION: i } }] })),
  }
  const text = Buffer.from(JSON.stringify(json)), pad = Buffer.concat([text, Buffer.alloc(-text.length & 3, 32)]), u32 = (...n) => Buffer.from(new Uint32Array(n).buffer)
  return new Uint8Array(Buffer.concat([u32(0x46546c67, 2, 28 + pad.length + bin.length, pad.length, 0x4e4f534a), pad, u32(bin.length, 0x004e4942), bin]))
}
const tray = box([0, 0, 0], [100, 20, 60]), lid = box([0, 20, 0], [100, 5, 60])

test('named nodes become parts that pull apart along their stack', async () => {
  const parts = await readParts(glb([['tray', tray], ['lid', lid]]))
  assert.deepEqual(Object.keys(parts), ['tray', 'lid'])
  assert.deepEqual(boxOf(parts), { min: [0, 0, 0], max: [100, 25, 60] })
  const away = pullApart(parts)
  assert.ok(away.lid[1] - away.tray[1] > 5)
  assert.deepEqual([away.lid[0], away.lid[2]], [0, 0])
  const { w, h, on } = footprint({ lid: parts.lid }, 10)
  assert.deepEqual([w, h, on.reduce((a, b) => a + b)], [10, 6, 60])
})

test('one lump splits where parts exported alone match it in place', async () => {
  const { model } = await readParts(glb([['result', [...tray, ...lid]]]), { name: 'model' })
  const alone = async (name, position) => Object.values(await readParts(glb([['result', position]]), { name }))
  const parts = splitParts(model, [...await alone('lid', lid), ...await alone('tray', box([500, 0, 0], [100, 20, 60]))])
  assert.deepEqual(Object.keys(parts).sort(), ['lid', 'tray'])
  assert.deepEqual(parts.tray.size, [100, 20, 60])
  assert.ok(sameShape(parts.lid, (await alone('lid', lid))[0]))
  assert.ok(!sameShape(parts.lid, parts.tray))
  assert.deepEqual(Object.keys(splitParts(model, await alone('other', box([900, 0, 0], [1, 1, 1])))), ['model'])
})
