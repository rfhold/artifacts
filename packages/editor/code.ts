import { basicSetup } from 'codemirror'
import { EditorState } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import { oneDark } from '@codemirror/theme-one-dark'
import { css } from '@codemirror/lang-css'
import { html } from '@codemirror/lang-html'
import { javascript } from '@codemirror/lang-javascript'
import { json } from '@codemirror/lang-json'
import { markdown } from '@codemirror/lang-markdown'
import { xml } from '@codemirror/lang-xml'
import { yaml } from '@codemirror/lang-yaml'
import { svelte } from '@replit/codemirror-lang-svelte'

const languages = {
  YAML: yaml,
  JSON: json,
  JavaScript: javascript,
  TypeScript: () => javascript({ typescript: true }),
  JSX: () => javascript({ jsx: true }),
  TSX: () => javascript({ jsx: true, typescript: true }),
  Svelte: svelte,
  SVG: xml,
  CSS: css,
  HTML: html,
  Markdown: markdown,
}

export type Language = keyof typeof languages | 'Plain text'

export function mountCode(parent: HTMLElement, language: Language, label: string, value: string, change: (value: string) => void, readonly: boolean) {
  return new EditorView({
    parent,
    doc: value,
    extensions: [
      basicSetup,
      oneDark,
      language === 'Plain text' ? [] : languages[language](),
      EditorView.lineWrapping,
      EditorState.readOnly.of(readonly),
      EditorView.editable.of(!readonly),
      EditorView.contentAttributes.of({ 'aria-label': label }),
      EditorState.tabSize.of(2),
      EditorView.updateListener.of(update => {
        if (update.docChanged) change(update.state.doc.toString())
      }),
    ],
  })
}
