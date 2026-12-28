import { createSignal } from 'solid-js'
import 'shell:dot'

export default function App() {
  const [count, setCount] = createSignal(0)
  return (
    <main data-dot class="dot-panel">
      <h1>Hello, Solid</h1>
      <button onClick={() => setCount(n => n + 1)}>Count: {count()}</button>
    </main>
  )
}
