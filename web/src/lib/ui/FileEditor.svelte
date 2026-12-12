<script lang="ts">
  import { Bold, Italic, Heading2, List, ListOrdered, Quote, Code, Undo2, Redo2 } from '@lucide/svelte'
  import type { Editor } from '@tiptap/core'
  import type { Language } from './editor/code'

  let { path, label = 'Contents', value = $bindable(''), onchange }: {
    path: string
    label?: string
    value?: string
    onchange?: (value: string) => void
  } = $props()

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
  let rich = $derived(language === 'Markdown' && !source)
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
    lastValue = next
    value = next
    onchange?.(next)
  }

  $effect(() => {
    void revision
    const mode = language
    const visual = rich
    const name = label
    const target = host
    let active = true
    let instance: { destroy: () => void } | undefined
    loading = true
    failed = false

    async function mount() {
      try {
        if (visual) {
          const { mountMarkdown } = await import('./editor/markdown')
          if (!active) return
          instance = editor = mountMarkdown(target, name, value, change)
        } else {
          const { mountCode } = await import('./editor/code')
          if (!active) return
          instance = mountCode(target, mode, name, value, change)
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

<div class="editor">
  <div class="bar">
    <strong>{label}</strong>
    <span>{language}</span>
    {#if language === 'Markdown'}
      <button type="button" onclick={() => source = !source}>{source ? 'Rich text' : 'Source'}</button>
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
  {#if loading}<p>Loading editor…</p>{/if}
  {#if failed}
    <textarea aria-label={label} {value} oninput={event => change(event.currentTarget.value)}></textarea>
  {/if}
  <div bind:this={host}></div>
</div>

<style>
  .editor {
    border: 1px solid var(--border);
    background: var(--canvas);
    border-radius: var(--radius);
    overflow: hidden;
    min-width: 0;
  }
  .editor:focus-within { border-color: var(--accent) }
  .bar, .tools {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    padding: 6px 10px;
    background: var(--surface);
    border-bottom: 1px solid var(--border);
  }
  .bar { min-height: 42px; gap: 8px; font-size: 13px }
  strong { font-weight: 550; margin-right: auto }
  span { color: var(--muted) }
  button {
    display: grid;
    place-items: center;
    cursor: pointer;
    background: none;
    border: none;
    border-radius: 5px;
    padding: 7px;
  }
  button:hover { color: var(--accent); background: var(--tint) }
  .bar button { color: var(--accent); padding: 4px 7px }
  .editor :global(.cm-editor) { font-size: 14px; background: var(--canvas); outline: none }
  .editor :global(.cm-scroller), .editor :global(.tiptap), textarea {
    min-height: 300px;
    max-height: 60vh;
    overflow: auto;
  }
  .editor :global(.cm-gutters) { background: var(--surface); border-right: 1px solid var(--border) }
  .editor :global(.tiptap), p, textarea { padding: 18px; outline: none }
  .editor :global(.tiptap p) { color: var(--ink) }
  .editor :global(.tiptap > * + *) { margin-top: .8em }
  .editor :global(.tiptap blockquote) { border-left: 3px solid var(--accent); padding-left: 12px; margin-left: 0 }
  .editor :global(.tiptap a) { text-decoration: underline; color: var(--accent) }
  .editor :global(.tiptap pre) { padding: 12px; background: var(--surface); white-space: pre-wrap }
  textarea { width: 100%; color: inherit; background: inherit; border: 0 }
</style>
