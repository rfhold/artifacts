import MarkdownIt from 'markdown-it'
import type { FileEditorProps } from './types'

const markdown = new MarkdownIt({ html: false })
export function sameMarkdown(original: string, serialized: string) {
  return markdown.render(original) === markdown.render(serialized)
}
markdown.renderer.rules.image = (tokens, index, options, env, renderer) => {
  const token = tokens[index]!
  token.attrSet('data-source', token.attrGet('src') ?? '')
  token.attrs = token.attrs?.filter(([key]) => key !== 'src') ?? []
  token.attrSet('alt', renderer.renderInlineAsText(token.children ?? [], options, env))
  return renderer.renderToken(tokens, index, options)
}

export function renderMarkdown(target: HTMLElement, value: string, getLinkHandler: () => FileEditorProps['onlink']) {
  target.innerHTML = markdown.render(value)
  const ids = new Set<string>()
  for (const heading of target.querySelectorAll('h1,h2,h3,h4,h5,h6')) {
    const slug = heading.textContent.trim().toLowerCase().replace(/[^\p{L}\p{M}\p{N}_\s-]/gu, '').replace(/\s+/g, '-') || 'section'
    let id = slug
    for (let i = 1; ids.has(id); i++) id = `${slug}-${i}`
    ids.add(id)
    heading.id = id
  }
  for (const anchor of target.querySelectorAll('a')) {
    const href = anchor.getAttribute('href') ?? ''
    if (/^(https?:|mailto:|tel:)/i.test(href)) {
      anchor.rel = 'noopener noreferrer'
      anchor.target = '_blank'
    } else if (/^(?:[a-z][\w+.-]*:|[/\\]{2})/i.test(href)) {
      anchor.removeAttribute('href')
    } else {
      anchor.onclick = event => {
        const onlink = getLinkHandler()
        if (!onlink) return
        event.preventDefault()
        onlink(href)
      }
    }
  }
  return { destroy: () => target.replaceChildren() }
}
