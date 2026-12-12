import { createSignal } from 'solid-js'

export default function App() {
  const [count, setCount] = createSignal(0)
  return (
    <main>
      <h1>Hello, Solid</h1>
      <button onClick={() => setCount(n => n + 1)}>Count: {count()}</button>
    </main>
  )
}
