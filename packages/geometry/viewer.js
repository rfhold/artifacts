import {
  Box3, Color, DirectionalLight, HemisphereLight, LoadingManager,
  PerspectiveCamera, Scene, Vector3, WebGLRenderer,
} from 'three'
import { OrbitControls } from 'three/addons/controls/OrbitControls.js'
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

function disposeModel(model) {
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

export function mountGlbViewer(element, { background = '#121820', surface, rim } = {}) {
  const renderer = new WebGLRenderer({ antialias: true, alpha: background === null })
  renderer.setPixelRatio(Math.min(devicePixelRatio || 1, 2))
  renderer.domElement.style.cssText = 'display:block;width:100%;height:100%;touch-action:none'
  renderer.domElement.setAttribute('aria-label', '3D model viewport')
  element.append(renderer.domElement)

  const scene = new Scene()
  scene.background = background === null ? null : new Color(background)
  scene.add(new HemisphereLight(0xf0f5ff, 0x687382, 1.8))
  const key = new DirectionalLight(0xffffff, 2.2)
  key.position.set(4, 6, 3)
  scene.add(key)
  const camera = new PerspectiveCamera(40, 1, 0.01, 1000)
  camera.position.set(3, 2, 3)
  const controls = new OrbitControls(camera, renderer.domElement)
  const manager = new LoadingManager()
  manager.setURLModifier(url => {
    if (!/^(data|blob):/i.test(url)) throw new Error('GLB assets must be self-contained.')
    return url
  })
  const loader = new GLTFLoader(manager)
  let model = null
  let generation = 0
  let disposed = false

  const draw = () => renderer.render(scene, camera)
  function resize() {
    const width = Math.max(element.clientWidth, 1)
    const height = Math.max(element.clientHeight, 1)
    camera.aspect = width / height
    camera.updateProjectionMatrix()
    renderer.setSize(width, height, false)
    draw()
  }
  const observer = new ResizeObserver(resize)
  observer.observe(element)
  controls.addEventListener('change', draw)
  resize()

  function fit() {
    if (!model || disposed) return
    const bounds = new Box3().setFromObject(model)
    const center = bounds.getCenter(new Vector3())
    const radius = Math.max(bounds.getSize(new Vector3()).length() / 2, 0.001)
    const vertical = camera.fov * Math.PI / 360
    const horizontal = Math.atan(Math.tan(vertical) * camera.aspect)
    const distance = 1.1 * radius / Math.sin(Math.min(vertical, horizontal))
    camera.position.copy(new Vector3(3, 2, 3).normalize().multiplyScalar(distance).add(center))
    camera.near = Math.max(radius / 1000, 0.000001)
    camera.far = Math.max(distance * 10, radius * 100)
    camera.updateProjectionMatrix()
    controls.target.copy(center)
    controls.update()
    draw()
  }

  function clear() {
    if (!model) return
    scene.remove(model)
    disposeModel(model)
    model = null
  }

  return {
    async setGlb(bytes, { signal } = {}) {
      if (disposed || signal?.aborted) return
      const request = ++generation
      if (bytes === null) {
        clear()
        draw()
        return
      }
      const gltf = await loader.parseAsync(glbBuffer(bytes), '')
      if (disposed || signal?.aborted || request !== generation) {
        for (const scene of gltf.scenes) disposeModel(scene)
        return
      }
      clear()
      model = gltf.scene
      if (surface || rim) {
        model.traverse(node => {
          if (!node.isMesh) return
          for (const material of [node.material].flat()) {
            if (!material?.isMeshStandardMaterial) continue
            if (surface) material.color.set(surface)
            if (rim) {
              material.onBeforeCompile = shader => {
                shader.uniforms.rimColor = { value: new Color(rim) }
                shader.fragmentShader = 'uniform vec3 rimColor;\n' + shader.fragmentShader.replace(
                  '#include <opaque_fragment>',
                  `float edge = 1.0 - abs(dot(normalize(vViewPosition), normal));
                  outgoingLight = mix(outgoingLight, rimColor, smoothstep(0.62, 0.96, edge));
                  #include <opaque_fragment>`,
                )
              }
            }
          }
        })
      }
      scene.add(model)
      fit()
    },
    fit,
    dispose() {
      if (disposed) return
      disposed = true
      observer.disconnect()
      controls.removeEventListener('change', draw)
      controls.dispose()
      clear()
      renderer.dispose()
      renderer.domElement.remove()
    },
  }
}
