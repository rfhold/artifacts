export const MIN = 6e4, H = 36e5

/* A slider snaps to these minutes. */
export const STOPS = [0, 5, 10, 15, 20, 25, 30, 45, 60, 90, 120, 180, 240, 360, 480]
export const stopAt = t => STOPS[Math.round(Math.min(1, Math.max(0, t)) * (STOPS.length - 1))]
export function levelOf(at) {
  if (!at) return 0
  const m = (at - Date.now()) / MIN
  if (m <= 0) return 0
  const i = STOPS.findIndex(s => s >= m)
  if (i < 0) return 1
  return (i - 1 + (m - STOPS[i - 1]) / (STOPS[i] - STOPS[i - 1])) / (STOPS.length - 1)
}
export const span = m => m < 60 ? `${m} min` : m % 60 ? `${Math.floor(m / 60)} h ${m % 60}` : `${m / 60} h`
export const clock = ms => new Date(ms).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })
export const short = ms => { const d = new Date(ms); return `${d.getHours() % 12 || 12}:${String(d.getMinutes()).padStart(2, '0')}` }
export function left(at) {
  const ms = at - Date.now()
  if (ms <= 0) return 'Now'
  if (ms > 14 * H) return new Date(at).toLocaleDateString([], { weekday: 'short' }) + ' ' + clock(at)
  return span(Math.max(1, Math.round(ms / MIN)))
}
export function countdown(at) {
  const s = Math.max(0, Math.round((at - Date.now()) / 1000)), p = n => String(n).padStart(2, '0')
  return s >= 3600 ? `${Math.floor(s / 3600)}:${p(Math.floor(s / 60) % 60)}` : `${p(Math.floor(s / 60))}:${p(s % 60)}`
}
export const daily = (h, add = 0) => { const d = new Date(); d.setDate(d.getDate() + add); d.setHours(h, 0, 0, 0); return +d }

const DAYS = ['sunday', 'monday', 'tuesday', 'wednesday', 'thursday', 'friday', 'saturday']
function hour(text) {
  const m = text?.match(/^(\d{1,2})(?::(\d\d))?\s*(am|pm)?$/i)
  if (!m || +m[1] > 23 || +(m[2] ?? 0) > 59 || m[3] && (+m[1] > 12 || !+m[1])) return
  return { h: m[3] ? m[1] % 12 + (/pm/i.test(m[3]) ? 12 : 0) : +m[1], m: +(m[2] ?? 0), exact: !!m[3] || +m[1] > 12 || !+m[1] }
}

/* “stretch in 20m”, “call at 3:30”, “bins every monday at 7pm”. */
export function parse(raw) {
  const text = raw.trim()
  const time = '(\\d{1,2}(?::\\d\\d)?\\s*(?:am|pm)?)'
  let m
  if (m = text.match(/^(.+?)\s+(?:in\s+)?(\d+(?:\.\d+)?)\s*(m|mins?|minutes?|h|hrs?|hours?)$/i)) {
    const after = m[2] * (/^h/i.test(m[3]) ? H : MIN)
    if (after >= MIN && after < 366 * 24 * H) return { title: m[1], at: Date.now() + after }
  }
  if (m = text.match(RegExp(`^(.+?)\\s+(?:(daily|every day)|every (${DAYS.join('|')}))(?:\\s+at\\s+${time})?$`, 'i'))) {
    const t = m[4] ? hour(m[4].trim()) : { h: 9, m: 0 }
    if (t) {
      const d = new Date(), day = m[3] && DAYS.indexOf(m[3].toLowerCase())
      d.setHours(t.h, t.m, 0, 0)
      while (+d <= Date.now() || m[3] && d.getDay() !== day) d.setDate(d.getDate() + 1)
      return { title: m[1], at: +d, every: m[3] ? 'weekly' : 'daily' }
    }
  }
  if (m = text.match(RegExp(`^(.+?)(\\s+tomorrow)?\\s+at\\s+${time}$`, 'i'))) {
    const t = hour(m[3].trim())
    if (t) {
      const d = new Date()
      if (m[2]) d.setDate(d.getDate() + 1)
      d.setHours(t.h, t.m, 0, 0)
      while (+d <= Date.now()) d.setTime(+d + (t.exact ? 24 : 12) * H)
      return { title: m[1], at: +d }
    }
  }
  if (m = text.match(/^(.+?)\s+tomorrow$/i)) return { title: m[1], at: daily(9, 1) }
  return { title: text, at: null }
}
