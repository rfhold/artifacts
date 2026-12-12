<script lang="ts">
  import Bold from '@lucide/svelte/icons/bold'
  import Italic from '@lucide/svelte/icons/italic'
  import Heading2 from '@lucide/svelte/icons/heading-2'
  import List from '@lucide/svelte/icons/list'
  import ListOrdered from '@lucide/svelte/icons/list-ordered'
  import Quote from '@lucide/svelte/icons/quote'
  import Code from '@lucide/svelte/icons/code'
  import Undo2 from '@lucide/svelte/icons/undo-2'
  import Redo2 from '@lucide/svelte/icons/redo-2'
  import type { Editor } from '@tiptap/core'
  import type { Language } from './code'
  import type { FileEditorProps } from './types'

  let { path, label = 'Contents', value = $bindable(''), onchange, readonly = false, onlink, resolveImage }: FileEditorProps = $props()

  const extensions = new Map<string, Language>([
    ['md', 'Markdown'], ['markdown', 'Markdown'], ['yaml', 'YAML'], ['yml', 'YAML'],
    ['json', 'JSON'], ['js', 'JavaScript'], ['mjs', 'JavaScript'], ['cjs', 'JavaScript'],
    ['jsx', 'JSX'], ['tsx', 'TSX'], ['svelte', 'Svelte'],
    ['ts', 'TypeScript'], ['mts', 'TypeScript'], ['cts', 'TypeScript'], ['svg', 'SVG'],
    ['css', 'CSS'], ['html', 'HTML'], ['htm', 'HTML'],
  ])
  const tools = [
    ['Heading', Heading2, (e: Editor) => e.chain().focus().toggleHeading({ level: 2 }).run()],
    ['Bold', Bold, (e: Editor) => e.chain().focus().toggleBold().run()],
    ['Italic', Italic, (e: Editor) => e.chain().focus().toggleItalic().run()],
    ['Bullet list', List, (e: Editor) => e.chain().focus().toggleBulletList().run()],
    ['Ordered list', ListOrdered, (e: Editor) => e.chain().focus().toggleOrderedList().run()],
    ['Quote', Quote, (e: Editor) => e.chain().focus().toggleBlockquote().run()],
    ['Code block', Code, (e: Editor) => e.chain().focus().toggleCodeBlock().run()],
    ['Undo', Undo2, (e: Editor) => e.chain().focus().undo().run()],
    ['Redo', Redo2, (e: Editor) => e.chain().focus().redo().run()],
  ] as const

  let language = $derived(extensions.get(path.trim().toLowerCase().split('.').at(-1)!) ?? 'Plain text')
  let source = $state(false)
  let sourceOnly = $state(false)
  let rich = $derived(language === 'Markdown' && (readonly || !source))
  let host: HTMLDivElement
  let editor = $state.raw<Editor>()
  let failed = $state(false)
  let loading = $state(true)
  let lastValue: string | undefined
  let revision = $state(0)

  $effect(() => {
    if (lastValue !== undefined && value !== lastValue) revision++
    lastValue = value
  })

  function change(next: string) {
    sourceOnly = false
    lastValue = next
    value = next
    onchange?.(next)
  }

  $effect(() => {
    if (loading || failed || !rich) return
    void value
    for (const image of host.querySelectorAll<HTMLImageElement>('img[data-source]')) {
      const src = image.dataset.source!
      const url = resolveImage ? resolveImage(src) : src
      if (url && (!/^[^/?#]*:/.test(url) || /^(https?:|blob:|data:image\/)/i.test(url))) {
        if (image.getAttribute('src') !== url) image.src = url
      } else image.removeAttribute('src')
    }
  })

  $effect(() => {
    void revision
    const mode = language
    const visual = rich
    const reading = readonly
    const name = label
    const target = host
    let active = true
    let instance: { destroy: () => void } | undefined
    loading = true
    failed = false

    async function mount() {
      try {
        if (visual && reading) {
          const { renderMarkdown } = await import('./preview')
          if (!active) return
          instance = renderMarkdown(target, value, () => onlink)
        } else if (visual) {
          const [{ mountMarkdown }, { sameMarkdown }] = await Promise.all([import('./markdown'), import('./preview')])
          if (!active) return
          const candidate = mountMarkdown(target, name, value, change)
          instance = candidate
          if (!sameMarkdown(value, candidate.getMarkdown())) {
            sourceOnly = source = true
            return
          }
          sourceOnly = false
          editor = candidate
        } else {
          const { mountCode } = await import('./code')
          if (!active) return
          instance = mountCode(target, mode, name, value, change, reading)
        }
        lastValue = value
      } catch {
        if (active) failed = true
      } finally {
        if (active) loading = false
      }
    }
    void mount()
    return () => {
      active = false
      instance?.destroy()
      editor = undefined
    }
  })
</script>

<div class="editor" class:preview={readonly && rich}>
  {#if !readonly}
    <div class="bar">
      <strong>{label}</strong>
      <span>{language}</span>
      {#if language === 'Markdown'}
        {#if sourceOnly}
          <span>Source mode preserves formatting unsupported by rich text.</span>
        {:else}
          <button type="button" onclick={() => source = !source}>{source ? 'Rich text' : 'Source'}</button>
        {/if}
      {/if}
    </div>
    {#if rich && editor}
      <div class="tools">
        {#each tools as [title, Glyph, run]}
          <button type="button" {title} aria-label={title} onmousedown={event => event.preventDefault()}
            onclick={() => editor && run(editor)}><Glyph size={16} /></button>
        {/each}
      </div>
    {/if}
  {/if}
  {#if loading}<p>Loading editor…</p>{/if}
  {#if failed}
    <textarea aria-label={label} {readonly} {value} oninput={event => change(event.currentTarget.value)}></textarea>
  {/if}
  <div bind:this={host} class:markdown={readonly && rich}></div>
</div>

<style>
  .editor {
    border: 1px solid var(--border, #414654);
    background: var(--canvas, #282c34);
    color: var(--ink, #edf0f7);
    border-radius: var(--radius, 8px);
    overflow: hidden;
    min-width: 0;
  }
  .editor.preview { border: 0; background: transparent; color: inherit; overflow: visible }
  .editor:focus-within { border-color: var(--accent, #9caeff) }
  .bar, .tools {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    padding: 6px 10px;
    background: var(--surface, #22262e);
    border-bottom: 1px solid var(--border, #414654);
  }
  .bar { min-height: 42px; gap: 8px; font-size: 13px }
  strong { font-weight: 550; margin-right: auto }
  span { color: var(--muted, #b6bece) }
  button {
    display: grid;
    place-items: center;
    cursor: pointer;
    color: inherit;
    background: none;
    border: none;
    border-radius: 5px;
    padding: 7px;
  }
  button:hover { color: var(--accent, #9caeff); background: var(--tint, #384054) }
  .bar button { color: var(--accent, #9caeff); padding: 4px 7px }
  .editor :global(.cm-editor) { font-size: 14px; background: var(--canvas, #282c34); outline: none }
  .editor :global(.cm-scroller), .editor :global(.tiptap), textarea {
    min-height: 300px;
    max-height: 60vh;
    overflow: auto;
  }
  .editor :global(.cm-gutters) { background: var(--surface, #22262e); border-right: 1px solid var(--border, #414654) }
  .editor :global(.tiptap), p, textarea { padding: 18px; outline: none }
  .markdown { line-height: 1.65; overflow-wrap: anywhere }
  .editor :global(.tiptap > * + *), .markdown :global(> * + *) { margin-top: .8em }
  .editor :global(blockquote) { border-left: 3px solid var(--accent, #9caeff); padding-left: 12px; margin-left: 0 }
  .editor :global(a) { text-decoration: underline; color: var(--accent, LinkText) }
  .editor :global(pre) { padding: 12px; background: var(--surface, #8882); white-space: pre-wrap }
  .editor :global(img) { max-width: 100%; height: auto }
  .markdown :global(table) { display: block; overflow: auto; border-collapse: collapse }
  .markdown :global(td), .markdown :global(th) { border: 1px solid var(--border, #8886); padding: .4em .8em }
  textarea { width: 100%; color: inherit; background: inherit; border: 0 }
</style>
