export const cap = t => t ? t[0].toUpperCase() + t.slice(1) : t
export const times = (n, word) => `${n.toLocaleString()} ${word}${n === 1 ? '' : 's'}`
export const count = (n, word) => `${['No', 'One', 'Two', 'Three', 'Four', 'Five', 'Six', 'Seven', 'Eight', 'Nine', 'Ten'][n] ?? n} ${word}${n === 1 ? '' : 's'}`
export const all = list => list.length < 2 ? list.join('') : `${list.slice(0, -1).join(', ')} and ${list.at(-1)}`
export const phrase = name => cap(name.replace(/([a-z\d])([A-Z])/g, '$1 $2').replace(/([A-Z])([A-Z][a-z])/g, '$1 $2').replace(/ [A-Z](?=[a-z])/g, t => t.toLowerCase()).replaceAll('_', ' '))
export function age(since, now = Date.now()) {
  const m = Math.max(1, Math.round((now - since) / 6e4))
  if (m < 60) return [m, 'minute']
  return m < 2880 ? [Math.round(m / 60), 'hour'] : [Math.round(m / 1440), 'day']
}
export const nap = hours => hours < 1 ? `${Math.max(1, Math.round(hours * 60))} min` : hours < 23.5 ? `${Math.round(hours)} h` : hours < 36 ? '1 day' : `${Math.round(hours / 24)} days`
