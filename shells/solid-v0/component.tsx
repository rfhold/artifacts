import { createEffect, onCleanup, onMount } from 'solid-js'
import { createClassComponent } from 'svelte/legacy'
import type { Component } from 'svelte'

export function adapt<Props extends Record<string, unknown>>(component: Component<Props>) {
  return function DotComponent(props: Props) {
    let target!: HTMLDivElement
    onMount(() => {
      const instance = createClassComponent({ component, target, props: { ...props } })
      createEffect(() => instance.$set({ ...props }))
      onCleanup(() => instance.$destroy())
    })
    return <div ref={target} />
  }
}
