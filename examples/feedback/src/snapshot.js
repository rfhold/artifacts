const policy = `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">`
const tags = new Set(`div span article main section aside header footer nav p h1 h2 h3 h4 h5 h6
  strong em b i small code pre blockquote ul ol li dl dt dd table thead tbody tfoot tr th td
  br hr figure figcaption time`.split(/\s+/))
const properties = `display box-sizing width max-width min-height padding margin gap flex flex-direction
  flex-wrap align-items justify-content grid-template-columns grid-column background-color color
  font-family font-size font-weight font-style line-height text-align white-space overflow-wrap
  border border-radius opacity`.split(/\s+/)

// Build fresh nodes both at capture and at display. The object store can contain arbitrary HTML.
function copy(node, live, depth = 0) {
  if (depth > 200) return
  if (node.nodeType === Node.TEXT_NODE) return document.createTextNode(node.data)
  if (node.nodeType !== Node.ELEMENT_NODE || !(node instanceof HTMLElement)) return
  if (node.matches(`script,style,template,noscript,link,meta,base,iframe,object,embed,canvas,
    video,audio,input,textarea,select,option,output,[contenteditable],[role=textbox],
    [data-feedback-private],[hidden]`) || node.isContentEditable) return
  const style = live ? getComputedStyle(node) : node.style
  if (style.display === 'none' || style.visibility === 'hidden' || style.contentVisibility === 'hidden') return
  const target = document.createElement(tags.has(node.localName) ? node.localName : 'div')
  for (const name of properties) {
    const value = style.getPropertyValue(name)
    if (value && !/url\s*\(|var\s*\(|[\\<>]/i.test(value)) target.style.setProperty(name, value)
  }
  for (const child of node.childNodes) {
    const safe = copy(child, live, depth + 1)
    if (safe) target.append(safe)
  }
  return target
}

function page(content) {
  return `<!doctype html><html><head><meta charset="utf-8">${policy}</head><body style="margin:0">${content}</body></html>`
}

export function capture() {
  if (document.documentElement.hasAttribute('data-feedback-private')) return page('')
  return page(copy(document.body, true)?.outerHTML ?? '')
}

export function preview(data) {
  const bytes = Uint8Array.from(atob(data), c => c.charCodeAt(0))
  const template = document.createElement('template')
  template.innerHTML = new TextDecoder().decode(bytes)
  const root = document.createElement('div')
  for (const child of template.content.childNodes) {
    const safe = copy(child, false)
    if (safe) root.append(safe)
  }
  return page(root.innerHTML)
}
