export function duration(seconds: number) {
  if (!Number.isFinite(seconds)) return 'Unavailable'
  const n = Math.max(0, Math.ceil(seconds))
  return [Math.floor(n / 3600), Math.floor(n / 60) % 60, n % 60]
    .map(part => String(part).padStart(2, '0')).join(':')
}

export function countdown(until: number, update: (seconds: number) => void) {
  if (!Number.isFinite(until)) throw RangeError('Invalid deadline')
  let timer: ReturnType<typeof setTimeout>
  function tick() {
    const left = Math.max(0, until - Date.now())
    if (left) timer = setTimeout(tick, left % 1000 || 1000)
    update(Math.ceil(left / 1000))
  }
  tick()
  return () => clearTimeout(timer)
}

export function zoned(time: number, timeZone: string, locale?: string) {
  return new Intl.DateTimeFormat(locale, {
    timeZone, dateStyle: 'medium', timeStyle: 'long',
  }).format(time)
}

export function recurrencePreview(occurrences: number[], timeZone: string, locale?: string) {
  return occurrences.map(time => ({ time, label: zoned(time, timeZone, locale) }))
}
