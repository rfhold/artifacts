import { onCleanup, onMount } from 'solid-js'
import { createFeedback } from 'artifact:feedback'
import { mount } from './todo.js'
import './style.css'

export default function App() {
  const feedback = createFeedback()
  let root!: HTMLElement
  onMount(() => {
    const unmount = mount(root, feedback)
    onCleanup(() => { unmount(); feedback.destroy() })
  })
  return <main ref={root} class="dots" />
}
