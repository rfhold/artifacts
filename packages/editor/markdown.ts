import { Editor } from '@tiptap/core'
import { Markdown } from '@tiptap/markdown'
import StarterKit from '@tiptap/starter-kit'
import Image from '@tiptap/extension-image'

const inlineImage = Image.extend({
  renderHTML({ node }) {
    const { src, alt, title } = node.attrs
    return ['img', { 'data-source': src, alt, title }]
  },
}).configure({ inline: true })

export function mountMarkdown(element: HTMLElement, label: string, content: string, change: (value: string) => void) {
  return new Editor({
    element,
    extensions: [StarterKit.configure({ link: { openOnClick: false } }), inlineImage, Markdown],
    editorProps: { attributes: { 'aria-label': label, role: 'textbox', 'aria-multiline': 'true' } },
    content,
    contentType: 'markdown',
    onUpdate: ({ editor }) => change(editor.getMarkdown()),
  })
}
