import { progress } from './motion.ts'

export type Point = { time: number; value: number | null }

export function plot(points: Point[]) {
  let min = Infinity, max = -Infinity
  for (const [i, point] of points.entries()) {
    if (!Number.isFinite(point.time) || i && point.time <= points[i - 1].time) {
      throw RangeError('Use distinct timestamps in ascending order')
    }
    if (point.value != null && Number.isFinite(point.value)) {
      min = Math.min(min, point.value)
      max = Math.max(max, point.value)
    }
  }
  const start = points[0]?.time, end = points[points.length - 1]?.time
  let path = '', connected = false
  const samples = points.map(({ time, value }) => {
    const x = start === end ? 150 : progress(time, start, end) * 300
    const y = value == null || !Number.isFinite(value) ? null
      : min === max ? 40 : 76 - progress(value, min, max) * 72
    if (y != null) path += `${connected ? 'L' : 'M'}${x.toFixed(2)} ${y.toFixed(2)}h0`
    connected = y != null
    return { time, value, x, y }
  })
  return { path, samples, start, end }
}

export function nearest(points: Point[], time: number) {
  if (!points.length) return -1
  let left = 0, right = points.length - 1
  while (left < right) {
    const mid = (left + right) >>> 1
    if (points[mid].time < time) left = mid + 1
    else right = mid
  }
  return left > 0 && time - points[left - 1].time <= points[left].time - time ? left - 1 : left
}
