import { LoadingManager } from 'three'
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js'

const maxGlbBytes = 64 * 1024 * 1024

function glbBuffer(bytes) {
  if (!(bytes instanceof Uint8Array) || bytes.length < 20 || bytes.length > maxGlbBytes) {
    throw new Error('Invalid GLB size.')
  }
  const header = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const jsonLength = header.getUint32(12, true)
  if (header.getUint32(0, true) !== 0x46546c67 || header.getUint32(4, true) !== 2 ||
      header.getUint32(8, true) !== bytes.length || header.getUint32(16, true) !== 0x4e4f534a ||
      jsonLength % 4 !== 0 || jsonLength > bytes.length - 20) {
    throw new Error('Invalid GLB v2 header.')
  }
  const document = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(20, 20 + jsonLength)))
  for (const collection of [document.buffers, document.images]) {
    if (collection?.some(item => item.uri !== undefined && !/^data:/i.test(item.uri))) {
      throw new Error('GLB assets must be self-contained.')
    }
  }
  return bytes.byteOffset === 0 && bytes.byteLength === bytes.buffer.byteLength
    ? bytes.buffer : bytes.slice().buffer
}

export function disposeModel(model) {
  const resources = new Set()
  const images = new Set()
  model.traverse(node => {
    if (node.geometry) resources.add(node.geometry)
    if (node.skeleton) resources.add(node.skeleton)
    const materials = Array.isArray(node.material) ? node.material : [node.material]
    for (const material of materials) {
      if (!material) continue
      resources.add(material)
      for (const value of Object.values(material)) {
        if (!value?.isTexture) continue
        resources.add(value)
        if (typeof value.source.data?.close === 'function') images.add(value.source.data)
      }
    }
  })
  for (const resource of resources) resource.dispose()
  for (const image of images) image.close()
}

const manager = new LoadingManager()
manager.setURLModifier(url => {
  if (!/^(data|blob):/i.test(url)) throw new Error('GLB assets must be self-contained.')
  return url
})
export const parseGlb = async bytes => new GLTFLoader(manager).parseAsync(glbBuffer(bytes), '')
