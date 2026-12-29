{
  // The page around the app keeps these files. Without its answer they load as usual.
  const { script, styles } = JSON.parse(document.currentScript.dataset.files)
  let done = false
  const add = (tag, props) => document.head.append(Object.assign(document.createElement(tag), props))
  function usual() {
    if (done) return
    done = true
    for (const href of styles) add('link', { rel: 'stylesheet', crossOrigin: '', href })
    add('script', { type: 'module', crossOrigin: '', src: script })
  }
  const whole = () => document.readyState === 'loading'
    ? new Promise(ready => document.addEventListener('DOMContentLoaded', ready, { once: true })) : undefined
  const timer = setTimeout(usual, 20000)
  window.addEventListener('message', async function hear({ source, data }) {
    if (source !== window.parent || data?.type !== 'artifact.files') return
    window.removeEventListener('message', hear)
    clearTimeout(timer)
    // Code split over several files must keep loading from its own address.
    if (!data.files || /\bimport\s*\(\s*["'`]\.|\bfrom\s*["'`]\.|\bimport\s*["'`]\./.test(data.files.code)) return usual()
    if (done) return
    done = true
    const base = script.slice(0, script.lastIndexOf('/') + 1), { code, sheets, fonts } = data.files
    const local = new Map(fonts.map(([name, font]) => [name, URL.createObjectURL(new Blob([font], { type: 'font/woff2' }))]))
    for (const css of sheets) {
      add('style', { textContent: css.replace(/url\(\.\/([^)"']+)\)/g, (_, name) => `url(${local.get(name) ?? base + name})`) })
    }
    await whole()
    add('script', {
      type: 'module', crossOrigin: '',
      src: URL.createObjectURL(new Blob([code.replaceAll('import.meta.url', JSON.stringify(new URL(script, location.href).href))], { type: 'text/javascript' })),
    })
  })
  window.parent.postMessage({ type: 'artifact.files', script, styles }, '*')
}
