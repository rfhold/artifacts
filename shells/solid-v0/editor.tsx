import { createEffect, onCleanup, onMount } from 'solid-js'
import { createClassComponent } from 'svelte/legacy'
import Editor from '@artifacts/editor'
import type { FileEditorProps } from '@artifacts/editor/types'

export function FileEditor(props: FileEditorProps) {
  let target!: HTMLDivElement
  onMount(() => {
    const editor = createClassComponent({ component: Editor, target, props: { ...props } })
    createEffect(() => editor.$set({ ...props }))
    onCleanup(() => editor.$destroy())
  })
  return <div ref={target} />
}
