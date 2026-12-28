/* Models as separate parts: read a GLB, pull it apart, cut it, point at it. */
import {
  BackSide, Box3, BufferAttribute, BufferGeometry, Color, DirectionalLight, EdgesGeometry, Group, HemisphereLight,
  LineBasicMaterial, LineSegments, Matrix4, Mesh, MeshBasicMaterial, MeshLambertMaterial, PerspectiveCamera, Plane,
  Points, Raycaster, Scene, ShaderMaterial, Sphere, Vector2, Vector3, WebGLRenderer,
} from 'three'
import { disposeModel, parseGlb } from './glb.js'

const AXES = { x: 0, y: 1, z: 2 }
const pause = () => new Promise(done => setTimeout(done))

/* { id: part }, where a part has its own geometry, box and surface area. Lengths are millimetres. */
export async function readParts(bytes, { signal, name: whole = 'part' } = {}) {
  const gltf = await parseGlb(bytes)
  const found = new Map()
  gltf.scene.updateMatrixWorld(true)
  gltf.scene.traverse(node => {
    if (!node.isMesh) return
    let named = node
    while (named && !named.userData.name) named = named.parent
    const name = named?.userData.name ?? ''
    if (!found.has(name)) found.set(name, [])
    const flat = (node.geometry.index ? node.geometry.toNonIndexed() : node.geometry.clone()).getAttribute('position').clone()
    found.get(name).push(flat.applyMatrix4(node.matrixWorld))
  })
  disposeModel(gltf.scene)
  const parts = {}
  let spare = 0
  for (const [name, pieces] of found) {
    await pause()
    signal?.throwIfAborted()
    let id = found.size === 1 ? whole : /^\s*$|^=>|^NAUO|^[\da-f]{8}-[\da-f]{4}/i.test(name) ? `part-${++spare}` : name
    while (Object.hasOwn(parts, id)) id += '-2'
    const position = new Float32Array(pieces.reduce((n, p) => n + p.count * 3, 0))
    let at = 0
    for (const p of pieces) for (let i = 0; i < p.count; i++) { position[at++] = p.getX(i); position[at++] = p.getY(i); position[at++] = p.getZ(i) }
    if (at) parts[id] = part(id, position)
  }
  return parts
}

function part(id, position) {
  const solid = new BufferGeometry()
  solid.setAttribute('position', new BufferAttribute(position, 3))
  solid.computeBoundingBox()
  solid.computeBoundingSphere()
  // Dots spread evenly over the surface.
  const count = position.length / 9, sum = new Float32Array(count), a = new Vector3(), b = new Vector3(), c = new Vector3()
  const corner = i => { a.fromArray(position, i * 9); b.fromArray(position, i * 9 + 3).sub(a); c.fromArray(position, i * 9 + 6).sub(a) }
  let area = 0
  for (let i = 0; i < count; i++) { corner(i); area += b.cross(c).length() / 2; sum[i] = area }
  let seed = 7
  const random = () => (seed = seed * 16807 % 2147483647) / 2147483647
  const n = 2600, points = new Float32Array(n * 3), away = new Float32Array(n * 3)
  for (let i = 0; i < n; i++) {
    const want = (i + random()) / n * area
    let lo = 0, hi = count - 1
    while (lo < hi) { const mid = lo + hi >> 1; if (sum[mid] < want) lo = mid + 1; else hi = mid }
    corner(lo)
    let u = random(), v = random()
    if (u + v > 1) { u = 1 - u; v = 1 - v }
    a.addScaledVector(b, u).addScaledVector(c, v).toArray(points, i * 3)
    away.set([random() - .5, random() - .5, random()], i * 3)
  }
  const cloud = new BufferGeometry()
  cloud.setAttribute('position', new BufferAttribute(points, 3))
  cloud.setAttribute('away', new BufferAttribute(away, 3))
  cloud.boundingSphere = new Sphere(new Vector3(), 1e6)
  let lines
  const { min, max } = solid.boundingBox
  return {
    id, area, points, min: min.toArray(), max: max.toArray(), size: max.clone().sub(min).toArray(),
    solid, cloud, get lines() { return lines ??= new EdgesGeometry(solid, 25) },
  }
}

/* A model exported as one lump, split where its triangles match parts that were also exported alone, in place. */
export function splitParts(lump, alone) {
  const position = lump.solid.attributes.position.array, owner = new Uint8Array(position.length / 9), at = new Map()
  const names = [''], left = [], key = (p, i) => {
    let a = 2166136261, b = 5381
    for (let k = 0; k < 3; k++) { const v = Math.round((p[i + k] + p[i + k + 3] + p[i + k + 6]) * 100); a = Math.imul(a ^ v, 16777619); b = Math.imul(b, 33) ^ v }
    // Flush parts share a face, so the side it looks to counts too.
    const u = [0, 1, 2].map(k => p[i + k + 3] - p[i + k]), v = [0, 1, 2].map(k => p[i + k + 6] - p[i + k])
    const n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]], most = Math.max(...n.map(Math.abs))
    const side = n.findIndex(c => Math.abs(c) === most)
    b = Math.imul(b, 33) ^ (side * 2 + (n[side] > 0))
    return (a >>> 0) * 1048576 + (b & 1048575)
  }
  for (let i = 0; i < owner.length; i++) { const k = key(position, i * 9), same = at.get(k); if (same) same.push(i); else at.set(k, [i]) }
  for (const { id, solid } of [...alone].sort((a, b) => a.solid.attributes.position.count - b.solid.attributes.position.count)) {
    const own = solid.attributes.position.array, mine = []
    let known = 0
    for (let i = 0; i < own.length; i += 9) {
      const same = at.get(key(own, i))
      if (!same) continue
      known++
      for (const t of same) if (!owner[t]) mine.push(t)
    }
    if (known < own.length / 9 * .95) left.push(id)
    else if (mine.length > own.length / 9 * .5) { names.push(id); for (const t of mine) owner[t] = names.length - 1 }
  }
  if (names.length === 1) return { [lump.id]: lump }
  const rest = owner.reduce((n, o) => n + !o, 0)
  if (rest) names[0] = left.length === 1 ? left[0] : 'the-rest'
  return Object.fromEntries(names.flatMap((id, o) => {
    const count = owner.reduce((n, v) => n + (v === o), 0)
    // A few stray triangles are not a part.
    if (count < Math.max(4, o ? 0 : owner.length * .002)) return []
    const own = new Float32Array(count * 9)
    let n = 0
    owner.forEach((v, t) => { if (v === o) { own.set(position.subarray(t * 9, t * 9 + 9), n); n += 9 } })
    return [[id, part(id, own)]]
  }))
}

export const sameShape = (a, b) => Math.abs(a.area - b.area) <= a.area * 2e-4 && [0, 1, 2].every(i => Math.abs(a.min[i] - b.min[i]) < .02 && Math.abs(a.max[i] - b.max[i]) < .02)

export function boxOf(parts) {
  const all = Object.values(parts), side = (f, k) => [0, 1, 2].map(i => all.length ? f(...all.map(p => p[k][i])) : 0)
  return { min: side(Math.min, 'min'), max: side(Math.max, 'max') }
}

/* Where each part goes when the model comes apart: straight out along one axis, clear of what it leaves behind. */
export function pullApart(parts) {
  const all = Object.values(parts), { min, max } = boxOf(parts), size = min.map((v, i) => Math.max(max[i] - v, 1e-6)), most = Math.max(...size)
  const away = Object.fromEntries(all.map(p => [p.id, [0, 0, 0]]))
  if (all.length < 2) return away
  const off = p => p.min.map((v, i) => ((v + p.max[i]) / 2 - (min[i] + max[i]) / 2) / size[i] * 2)
  const from = new Map(all.map(p => [p, off(p)])), far = p => Math.max(...from.get(p).map(Math.abs))
  const order = [...all].sort((a, b) => far(a) - far(b)), middle = order[0]
  const edges = {}
  for (const p of order.slice(1)) {
    const d = from.get(p).map((v, i) => v - from.get(middle)[i]), reach = d.map((v, i) => Math.abs(v) * (i === 1 ? 1.6 : 1)), axis = reach.indexOf(Math.max(...reach)), out = d[axis] < 0 ? -1 : 1
    const key = `${axis}${out}`, edge = edges[key] ?? (out > 0 ? middle.max[axis] : middle.min[axis])
    const move = Math.min(most * 1.2, Math.max(0, out > 0 ? edge - p.min[axis] : p.max[axis] - edge) + most * .08)
    away[p.id][axis] = move * out
    edges[key] = out > 0 ? Math.max(edge, p.max[axis] + move) : Math.min(edge, p.min[axis] - move)
  }
  return away
}

/* The shadow of some parts on the bed, as cells. */
export function footprint(parts, cell) {
  const { min, max } = boxOf(parts), w = Math.max(1, Math.ceil((max[0] - min[0]) / cell)), h = Math.max(1, Math.ceil((max[2] - min[2]) / cell)), on = new Uint8Array(w * h)
  for (const { solid } of Object.values(parts)) {
    const pos = solid.attributes.position.array
    for (let i = 0; i < pos.length; i += 9) {
      const [a, b, c] = [0, 3, 6].map(k => [(pos[i + k] - min[0]) / cell, (pos[i + k + 2] - min[2]) / cell]), d = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
      if (Math.abs(d) < 1e-6) continue
      const x0 = Math.max(0, Math.floor(Math.min(a[0], b[0], c[0]) - .5)), x1 = Math.min(w, Math.max(a[0], b[0], c[0])), y1 = Math.min(h, Math.max(a[1], b[1], c[1]))
      for (let y = Math.max(0, Math.floor(Math.min(a[1], b[1], c[1]) - .5)); y < y1; y++) for (let x = x0; x < x1; x++) {
        const px = x + .5, py = y + .5, u = ((px - a[0]) * (c[1] - a[1]) - (py - a[1]) * (c[0] - a[0])) / d, t = ((b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0])) / d
        if (u >= -.001 && t >= -.001 && u + t <= 1.001) on[y * w + x] = 1
      }
    }
  }
  return { w, h, on }
}

/* Browsers allow few WebGL contexts, so every scene shares one and copies its picture out. */
let shared
const scenes = new Set()
function renderer() {
  if (shared) return shared
  shared = new WebGLRenderer({ antialias: true, alpha: true })
  shared.setPixelRatio(1)
  shared.localClippingEnabled = true
  shared.setScissorTest(true)
  shared.domElement.addEventListener('webglcontextrestored', () => scenes.forEach(s => s.touch()))
  return shared
}
function paint(canvas, world, camera, w, h) {
  const gl = renderer(), W = Math.max(gl.domElement.width, w), H = Math.max(gl.domElement.height, h)
  if (W !== gl.domElement.width || H !== gl.domElement.height) gl.setSize(W, H, false)
  gl.setViewport(0, 0, w, h)
  gl.setScissor(0, 0, w, h)
  gl.render(world, camera)
  if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h }
  const g = canvas.getContext('2d')
  g.clearRect(0, 0, w, h)
  g.drawImage(gl.domElement, 0, H - h, w, h, 0, 0, w, h)
}

const TONE = { rest: ['#7d828c', '#000', .55], you: ['#faf5eb', '#000', .6], sys: ['#b3c7e6', '#000', .6], bad: ['#ff7a69', '#000', .5], dim: ['#303238', '#8d929c', .3] }
const VERTEX = `attribute vec3 away; uniform float t, size, reach; varying float a;
void main() {
  float k = clamp(t * 1.6 - away.z * .6, 0., 1.); k = 1. - pow(1. - k, 3.);
  a = .12 + .88 * k;
  gl_Position = projectionMatrix * modelViewMatrix * vec4(position + vec3(away.x, away.z * .9 + .1, away.y) * reach * (1. - k), 1.);
  gl_PointSize = size;
}`
const FRAGMENT = 'uniform vec3 color; varying float a; void main() { vec2 c = gl_PointCoord - .5; if (dot(c, c) > .25) discard; gl_FragColor = vec4(color, a); }'

/* A live picture of some parts. Set yaw, pitch, zoom, pull (0 to 1), cut (0 to 1 or null), axis and each part's form and
   tone, then touch(). A part forms from its own dots as `form` goes from 0 to 1. It ends when its parent leaves the page. */
export function createScene(parent, { yaw = .7, pitch = .5, fit = 1 } = {}) {
  renderer()
  const canvas = document.createElement('canvas')
  canvas.style.cssText = 'position:absolute;inset:0;width:100%;height:100%;touch-action:none'
  canvas.setAttribute('aria-hidden', 'true')
  parent.append(canvas)
  const world = new Scene(), camera = new PerspectiveCamera(26, 1, 1, 20000), key = new DirectionalLight(0xffffff, 2.4)
  world.add(new HemisphereLight(0xffffff, 0x2b2d33, 1.5), key, key.target)
  const plane = new Plane(new Vector3(-1, 0, 0), 0), parts = {}, ray = new Raycaster()
  const cam = { yaw, pitch, dist: 0, at: new Vector3(), pull: 0, cut: null }
  let dirty = true, jump = true, W = 0, H = 0, last = 0, on = true
  const S = { canvas, parts, yaw, pitch, fit, zoom: 1, pull: 0, cut: null, axis: 'x', spin: 0, frame: null, after: null, touch: () => { dirty = true } }

  function drop(p, keep) {
    world.remove(p.group)
    for (const m of [p.fill, p.inside, p.wire, p.dots]) m.dispose()
    if (!keep?.has(p.part)) for (const mesh of [p.mesh, p.lines, p.cloud]) mesh.geometry.dispose()
  }
  /* Show these parts instead. Options per part: { away: [x, y, z], form }. */
  S.set = (next, options = {}) => {
    const keep = new Set(Object.values(next))
    if (!Object.keys(parts).length) jump = true
    for (const p of Object.values(parts)) drop(p, keep)
    for (const id in parts) delete parts[id]
    for (const [id, part] of Object.entries(next)) {
      const { away = [0, 0, 0], form = 1 } = options[id] ?? {}, group = new Group(), clip = [plane]
      const fill = new MeshLambertMaterial({ color: TONE.rest[0], flatShading: true, polygonOffset: true, polygonOffsetFactor: 1, polygonOffsetUnits: 1 })
      const inside = new MeshBasicMaterial({ color: '#faf5eb', side: BackSide, clippingPlanes: clip })
      const wire = new LineBasicMaterial({ color: '#000', transparent: true, opacity: .55 })
      const dots = new ShaderMaterial({ transparent: true, depthWrite: false, vertexShader: VERTEX, fragmentShader: FRAGMENT,
        uniforms: { t: { value: 0 }, size: { value: 2 }, reach: { value: Math.max(...part.size) * .9 }, color: { value: new Color('#b3c7e6') } } })
      const mesh = new Mesh(part.solid, fill), back = new Mesh(part.solid, inside), lines = new LineSegments(part.lines, wire), cloud = new Points(part.cloud, dots)
      mesh.userData.id = id
      group.add(mesh, back, lines, cloud)
      world.add(group)
      parts[id] = { id, part, away, group, mesh, back, lines, cloud, fill, inside, wire, dots, clip, form, shown: form, tone: 'rest', ink: '#b3c7e6' }
    }
    dirty = true
  }
  /* Skip the glide to the next framing. */
  S.snap = () => { jump = dirty = true; cam.yaw = S.yaw; cam.pitch = S.pitch; cam.pull = S.pull }

  const bounds = new Box3(), tmp = new Box3(), v = new Vector3(), dir = new Vector3(), shade = new Color()
  function place() {
    bounds.makeEmpty()
    for (const p of Object.values(parts)) {
      p.group.position.fromArray(p.away).multiplyScalar(cam.pull)
      if (p.form > 0 || p.shown > .01) bounds.union(tmp.copy(p.part.solid.boundingBox).applyMatrix4(new Matrix4().setPosition(p.group.position)))
    }
  }
  function aim() {
    if (S.frame) { bounds.min.fromArray(S.frame.min); bounds.max.fromArray(S.frame.max) }
    if (bounds.isEmpty()) bounds.set(new Vector3(-50, -50, -50), new Vector3(50, 50, 50))
    camera.aspect = W / H
    // Exact fit of the eight corners for this angle.
    dir.set(Math.sin(cam.yaw) * Math.cos(cam.pitch), Math.sin(cam.pitch), Math.cos(cam.yaw) * Math.cos(cam.pitch))
    const mid = bounds.getCenter(new Vector3()), right = new Vector3(Math.cos(cam.yaw), 0, -Math.sin(cam.yaw)), up = new Vector3().crossVectors(dir, right)
    const ty = Math.tan(camera.fov * Math.PI / 360), tx = ty * camera.aspect
    let want = 0
    for (let i = 0; i < 8; i++) {
      v.set(i & 1 ? bounds.max.x : bounds.min.x, i & 2 ? bounds.max.y : bounds.min.y, i & 4 ? bounds.max.z : bounds.min.z).sub(mid)
      want = Math.max(want, v.dot(dir) + Math.max(Math.abs(v.dot(right)) / tx, Math.abs(v.dot(up)) / ty))
    }
    want *= 1.12 / S.fit / S.zoom
    const k = jump ? 1 : .16
    jump = false
    cam.dist += (want - cam.dist) * k
    cam.at.lerp(mid, k)
    camera.position.copy(dir).multiplyScalar(cam.dist).add(cam.at)
    camera.lookAt(cam.at)
    camera.near = cam.dist / 50
    camera.far = cam.dist * 6
    camera.updateProjectionMatrix()
    camera.updateMatrixWorld()
    key.position.copy(camera.position).addScaledVector(right, -cam.dist * .5).addScaledVector(up, cam.dist * .7)
    key.target.position.copy(cam.at)
    return Math.abs(want - cam.dist) > want * .001 || mid.distanceTo(cam.at) > want * .001
  }

  const watch = new IntersectionObserver(list => { on = list.at(-1).isIntersecting; dirty = true })
  watch.observe(parent)
  scenes.add(S)
  requestAnimationFrame(function loop(now) {
    if (!canvas.isConnected && last) {
      watch.disconnect()
      scenes.delete(S)
      for (const p of Object.values(parts)) drop(p)
      return
    }
    requestAnimationFrame(loop)
    const w = parent.clientWidth, h = parent.clientHeight, dt = Math.min(50, now - (last || now)), ratio = Math.min(devicePixelRatio || 1, 2)
    last = now
    if (!on || !w || !h) return
    if (w !== W || h !== H) { W = w; H = h; dirty = jump = true }
    if (S.spin) { S.yaw += S.spin * dt / 1000; dirty = true }
    if (!dirty) return
    let busy = false
    const near = (a, b, k) => { if (Math.abs(a - b) < .0005) return b; busy = true; return a + (b - a) * k }
    cam.yaw = near(cam.yaw, S.yaw, .3)
    cam.pitch = near(cam.pitch, S.pitch, .3)
    cam.pull = near(cam.pull, S.pull, .25)
    cam.cut = S.cut === null ? null : near(cam.cut ?? S.cut, S.cut, .35)
    for (const p of Object.values(parts)) {
      if (p.shown !== p.form) {
        const step = dt / (p.form > p.shown ? 1100 : 500)
        p.shown = p.form > p.shown ? Math.min(p.form, p.shown + step) : Math.max(p.form, p.shown - step)
        busy = true
      }
      const done = p.shown >= 1, cut = cam.cut !== null && done, [color, line, opacity] = TONE[p.tone]
      p.mesh.visible = p.lines.visible = done
      p.cloud.visible = !done && p.shown > .001
      p.back.visible = cut
      p.dots.uniforms.t.value = p.shown
      p.dots.uniforms.size.value = 2.1 * ratio
      p.dots.uniforms.color.value.set(p.ink).convertLinearToSRGB()
      p.fill.color.lerp(shade.set(color), .25)
      if (Math.abs(p.fill.color.r - shade.r) + Math.abs(p.fill.color.b - shade.b) > .003) busy = true
      p.wire.color.set(line)
      p.wire.opacity = opacity
      p.fill.clippingPlanes = p.wire.clippingPlanes = cut ? p.clip : null
    }
    place()
    if (cam.cut !== null) {
      const i = AXES[S.axis], { min, max } = boxOf(Object.fromEntries(Object.values(parts).map(p => [p.id, p.part])))
      plane.normal.set(0, 0, 0).setComponent(i, -1)
      plane.constant = min[i] + (max[i] - min[i]) * cam.cut
    }
    if (aim()) busy = true
    paint(canvas, world, camera, Math.round(w * ratio), Math.round(h * ratio))
    S.after?.(w, h)
    dirty = busy
  })

  /* The part under a point on screen, and the spot on it in model millimetres. */
  S.pick = (x, y) => {
    const b = canvas.getBoundingClientRect()
    ray.setFromCamera(new Vector2((x - b.left) / b.width * 2 - 1, 1 - (y - b.top) / b.height * 2), camera)
    const hit = ray.intersectObjects(Object.values(parts).filter(p => p.mesh.visible).map(p => p.mesh), false)
      .find(h => S.cut === null || plane.distanceToPoint(h.point) >= 0)
    return hit ? { id: hit.object.userData.id, point: hit.point.clone().sub(hit.object.parent.position).toArray() } : null
  }
  S.project = (id, point) => {
    const p = parts[id]
    if (point) v.fromArray(point)
    else p.part.solid.boundingBox.getCenter(v)
    v.add(p.group.position).project(camera)
    return { x: (v.x + 1) / 2 * W, y: (1 - v.y) / 2 * H }
  }
  return S
}
