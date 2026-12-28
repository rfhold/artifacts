# Dot for Solid v0 and Svelte v0

Import `shell:dot` once. Put `data-dot` on a container to scope its theme. Other imports work without the theme.
The theme includes local WOFF2 copies of the Artifacts fonts and both licenses. `icons` contains SVG path data for a `0 0 24 24` viewBox.

```svelte
<script>
  import 'shell:dot'
  import { Dial, Switch } from 'shell:controls'
  import { Sparkline } from 'shell:charts'
  let level = $state(20)
  const samples = [{ time: 1000, value: 0 }, { time: 2000, value: null }, { time: 3000, value: 12 }]
</script>

<main data-dot class="dot-panel">
  <Switch label="Lamp" value={level > 0} onChange={on => level = on ? 20 : 0} />
  <Dial label="Level" value={level} onChange={next => level = next} />
  <Sparkline label="Samples" points={samples} />
</main>
```

```tsx
import 'shell:dot'
import { createSignal } from 'solid-js'
import { Dial, Switch } from 'shell:controls'

export default function App() {
  const [level, setLevel] = createSignal(20)
  return <main data-dot="" class="dot-panel">
    <Switch label="Lamp" value={level() > 0} onChange={on => setLevel(on ? 20 : 0)} />
    <Dial label="Level" value={level()} onChange={setLevel} />
  </main>
}
```

## Controls, time and charts

- `shell:controls` exports `Range`, `Dial`, `Switch` and `Segmented`. Each accepts `label`, `value`, `onChange`, `pending` and `disabled`.
  Pass `options: {value: string, label: string, disabled?: boolean}[]` to `Segmented`.
  The numeric controls accept `min`, `max`, `step`, `format` and `onPreview`.
  Keep `onPreview` local. Commit changes in `onChange`. Use `pending` until the operation settles.
- `shell:time` exports `DurationDial` with seconds as its unit. Its defaults span 0–3600 seconds in one-minute steps.
  `duration(seconds)` formats elapsed time. `countdown(deadlineMs, update)` returns a cleanup function.
  `zoned(epochMs, timeZone, locale?)` and `recurrencePreview(epochMsArray, timeZone, locale?)` format server occurrences.
- `shell:intents` re-exports `{ intents }` from `shell:bridge`. Call `intents.preview(definition)` for schedule occurrences in the installed app.
  Use `list`, `inspect`, `history`, `create`, `update`, `pause`, `resume`, `snooze`, `cancel`, `enableDelivery` and `disableDelivery` per the bridge contract.
- `shell:charts` exports `Sparkline`, `Gauge`, `plot(points)` and `nearest(points, epochMs)`.
  Pass `Sparkline` a `label` and ascending, distinct `{time: epochMs, value: number | null}` points.
  Use `null` to mark a gap. `cursor` and `onCursor` share a time across charts.
  `format` and `formatTime` control text. `Gauge` accepts `label`, `value`, `min`, `max` and `format`.

## Live resources

```ts
import { live } from 'shell:live'

const scope = new AbortController()
const temperature = live.resource({
  server: 'home',
  uri: 'smarthome://states/sensor.living_room_temperature',
  refreshOn: { event: 'entity.state.changed', arguments: { entityId: 'sensor.living_room_temperature' } },
  signal: scope.signal,
  staleMs: 60_000,
})
const off = temperature.subscribe(snapshot => {
  const { value, observedAt, freshness, connection, pending, refreshing, error } = snapshot
  // Render only authorized fields. Distinguish a zero from an absent value.
})
```

Use actual aliases, URIs, event names and arguments from discovery. Without `select(raw)`, `value` contains the MCP read response.
Supply `observedAt(raw)` for provider time in epoch milliseconds. Otherwise the resource uses local receipt time and respects the five-second host cache window.
`freshness` reports `unknown`, `fresh` or `stale`. A transport error clears the value.

The first subscriber starts the resource. With `refreshOn`, the resource waits for an active checkpoint or event before its first snapshot.
It coalesces event bursts, resumes with the last cursor and reads again after a gap.
For snapshot-only providers, omit `refreshOn`. Optional `pollMs` sets a minimum interval of five seconds.
Call `temperature.refresh()` to request another read. Wrap one authorized write in `temperature.action(() => write())` to track `pending` and reconcile.
The wrapper never retries a write. Check tool `isError` and handle ambiguous outcomes explicitly.

Each instance holds its own state. Share an instance only within one launch, identity, alias, URI and permission revision.
On a grant or identity change, call `scope.abort()` or `temperature.dispose()`. Create a new resource for the new scope.
The bridge does not expose a revision change feed. The resource also closes on recognizable access errors.
Use Svelte `$temperature` for automatic subscription cleanup, or return `off` from `onMount`. In Solid, call `onCleanup(off)`.
The last unsubscribe aborts all reads and streams and clears the snapshot.

## Layout, feedback and media

- `shell:layout`: use `.dot-split`, `.dot-panel`, `.dot-row`, `.dot-dock`, `.dot-shelf` and `dialog.dot-drawer` inside the theme.
  `scrollShelf(element, -1 | 1)` supports previous and next buttons. `overlay(dialog, onClose?)` opens a native modal and returns a cleanup function.
- `shell:input`: `drag(element, {start?, move, end?, cancel?})` captures a primary pointer.
  `shortcuts(root, {Escape: close})` binds keys. Both functions return cleanup functions.
  `directionalFocus(root, 'ArrowDown')` selects a visible target in that direction.
- `shell:motion`: `reducedMotion()`, `progress(value, start, end)`, `transition(element, frames, durationMs?)` and `spring(from, to, update, speed?)`.
  Cancel a transition with `.cancel()`. Call the function that `spring` returns to stop it.
- `shell:dots`: the canvas dot engine behind full-screen apps such as Todo, Home and Cluster, in plain DOM for both UI shells. Give the root element the class `dots`.
  - `dots(parent, draw)` adds a canvas and calls `draw(g, width, height, now)` on each visible frame. Draw with `dot`, `digits` and `level`.
  - `keyed(parent, make, update)` keeps rows and glides them into place. `dissolve(app, element)` turns words into dots.
  - `drag(element, {start?, move?, end?, tap?, slop?})` tells taps from slides. Return `false` from `start` to let the page scroll.
  - `viewBar(parent, views, pick)` switches between views. `toaster(app)` returns `(message, undo?) => void`.
  - `stage(root, store, views, { recall, remember })` shows one `{name, icon, run(app, store)}` view at a time and reopens the last one. It returns `show(index)` to switch views from code.
    The store needs `on(listener)`; it receives `status` and `toast`. `sheet(root, store, title)` opens a full page over the views, with `body`, `foot`, `close()` and `closed(listener)`.
- `shell:feedback`: `toast(root, message, undo?)` returns a dismiss function. `await confirm(root, message, acceptLabel?, signal?)` resolves to a boolean.
  `progress(root, label)` returns `update(fraction?)` and `dispose()`. Place the root inside the theme.
- `shell:spatial`: `floorPlan(regions, selectId)` returns `{svg, list}`. Append both for equivalent access.
  Regions use `{id, label, x, y, width, height}`. `hitTest(regions, point)`, `zoom(view, anchor, factor)` and `project(view, screenPoint)` use `{x, y}` points.
  `viewport(frame, layer, onTap?)` exposes `pan(dx, dy)`, `zoom(factor, anchor?)`, `reset()`, `current()` and `dispose()`.
  Use a separate frame with `overflow: hidden`. Provide buttons for pan, zoom and reset.
- `shell:media`: `imageViewport` aliases `viewport`. Give each `playback(mediaElement, signal?)` a dedicated audio or video element.
  `attach(blobOrMediaStream)` takes ownership of the source. Use `play()`, `pause()`, `seek(seconds)` and `stop()`.
  A hidden document stops the tracks and releases blob URLs. Call `dispose()` on unmount. Use a fresh source after interruption.
