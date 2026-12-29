{
  // Runs before the page's modules, so the app loads at once and nothing it says early is lost.
  const frame = document.querySelector('iframe')
  const { __artifactBuild: build, __artifactFrame: key } = window
  const assets = `/builds/${build}/_frame/${key}/assets/`
  const url = new URL(location.href)
  url.searchParams.set('__build', build)
  url.searchParams.set('__frame', key)

  // Browsers do not cache for a sandboxed frame. This page can, so it hands the files over.
  const get = async (path, options) => {
    const response = await fetch(path, { redirect: 'error', ...options })
    if (!response.ok) throw Error('Missing file')
    return response
  }
  async function files({ script, styles }) {
    if (![script, ...styles].every(path => typeof path === 'string' && path.startsWith(assets) && !path.includes('..'))) return null
    const [code, ...sheets] = await Promise.all([script, ...styles].map(async path => (await get(path)).text()))
    const names = [...new Set(sheets.flatMap(css => [...css.matchAll(/url\(\.\/([\w.-]+\.woff2)\)/g)].map(m => m[1])))]
    // Fonts never hold up the app. One that is not here yet comes from the server, and from here the next time.
    const fonts = await Promise.all(names.map(async name => {
      try { return [name, await (await get(assets + name, { cache: 'only-if-cached', mode: 'same-origin' })).blob()] } catch { return [name] }
    }))
    const missing = fonts.filter(([, font]) => !font)
    if (missing.length) setTimeout(() => missing.forEach(([name]) => get(assets + name).then(r => r.blob()).catch(() => {})), 3000)
    return { code, sheets, fonts: fonts.filter(([, font]) => font) }
  }

  window.__artifactReady = new Promise(ready => {
    window.addEventListener('message', async ({ source, origin, data }) => {
      if (source !== frame.contentWindow || origin !== 'null') return
      if (data?.type === 'bridge.ready') ready()
      if (data?.type === 'artifact.title') window.__artifactTitle = data.title
      if (data?.type === 'artifact.files' && Array.isArray(data.styles)) {
        source.postMessage({ type: 'artifact.files', files: await files(data).catch(() => null) }, '*')
      }
    })
  })
  frame.src = url
}
