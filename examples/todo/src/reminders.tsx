import { For, Show, createMemo, createSignal, onCleanup, onMount } from 'solid-js'
import { notifications } from 'shell:bridge'
import { intents } from 'shell:intents'
import { DurationDial, duration, recurrencePreview, zoned } from 'shell:time'
import { active, definition, left, reminderId, shortcut, taskTrigger } from './model'
import type { Definition, Reminder, Task } from './model'

type Occurrence = { scheduledAt: number; outcome: string; receipts: { status: string }[] }

export function createReminders(paired: boolean) {
  const [items, setItems] = createSignal<Reminder[]>([])
  const [pending, setPending] = createSignal(false)
  const [error, setError] = createSignal('')
  const [readError, setReadError] = createSignal('')
  const [ready, setReady] = createSignal(false)
  let generation = 0
  let disposed = false
  async function refresh() {
    if (!paired || disposed || pending()) return
    const seq = ++generation
    try {
      const rows: Reminder[] = await intents.list()
      if (seq !== generation) return
      const prior = new Map(items().map(item => [item.id, item]))
      setItems(rows.map(row => {
        const previous = prior.get(row.id)
        return previous && JSON.stringify(previous) === JSON.stringify(row) ? previous : row
      }))
      setReadError('')
      setReady(true)
    } catch (err) {
      if (seq !== generation) return
      setReadError(String(err))
      setReady(false)
      setItems([])
    }
  }
  async function change(action: () => Promise<Reminder>) {
    if (pending() || !ready()) return false
    generation++
    setPending(true)
    setError('')
    try {
      const result = await action()
      setItems(current => [result, ...current.filter(item => item.id !== result.id)])
      return true
    } catch (err) {
      setError(String(err))
      return false
    } finally {
      setPending(false)
      void refresh()
    }
  }
  onMount(() => {
    if (!paired) return
    void refresh()
    const timer = setInterval(() => { if (!document.hidden) void refresh() }, 15_000)
    onCleanup(() => {
      disposed = true
      generation++
      clearInterval(timer)
    })
  })
  return {
    items, pending, ready, change, refresh, error: () => readError() || error(), clearError: () => setError(''),
    save: (def: Definition, prior?: Reminder) => change(() =>
      prior ? intents.update(def, prior.revision) : intents.create(def)),
  }
}

type Schedule = ReturnType<typeof createReminders>
type PanelProps = { schedule: Schedule; now: number }

export function ReminderEditor(props: {
  task: Task; storeId: string; prior?: Reminder; stale: boolean; initial: string; schedule: Schedule; close: () => void
}) {
  const [local, setLocal] = createSignal(props.initial)
  const [repeat, setRepeat] = createSignal('once')
  const [error, setError] = createSignal('')
  const [preview, setPreview] = createSignal<{ def: Definition; dates: number[] }>()
  const [checking, setChecking] = createSignal(false)
  const blocked = () => props.schedule.pending() || checking()
  const prior = props.prior
  const task = props.task
  let heading!: HTMLHeadingElement
  onMount(() => heading.focus())

  function reset() {
    setError('')
    setPreview(undefined)
  }
  async function submit() {
    if (blocked() || props.stale || !props.schedule.ready()) return
    setError('')
    const current = preview()
    if (current) {
      if (await props.schedule.save(current.def, prior)) props.close()
      return
    }
    setChecking(true)
    try {
      const trigger = taskTrigger(local(), repeat(), Date.now())
      const id = prior?.id ?? await reminderId(props.storeId, task.id)
      const def = definition(id, trigger, { storeId: props.storeId, collection: 'todos', id: task.id })
      const { occurrences } = await intents.preview(def)
      if (occurrences[0] !== +new Date(local())) {
        throw Error('Choose the next date for this repeat interval, or use a one-time reminder.')
      }
      setPreview({ def, dates: occurrences })
    } catch (err) {
      setError(String(err))
    } finally {
      setChecking(false)
    }
  }
  return <form class="dot-panel" data-feedback-private="" onSubmit={e => { e.preventDefault(); void submit() }}>
    <h2 ref={heading} tabIndex={-1}>Personal reminder{props.stale ? '' : ` · ${task.fields.title}`}</h2>
    <Show when={props.stale}>
      <p role="alert">The task or reminder changed or is unavailable. Close this draft and review the latest version.</p>
    </Show>
    <div class="dot-row">
      <For each={[10, 30, 60, 0]}>{minutes =>
        <button type="button" disabled={blocked()} onClick={() => {
          setLocal(shortcut(minutes, Date.now()))
          reset()
        }}>{minutes ? minutes === 60 ? '1 hour' : `${minutes} min` : 'Tomorrow'}</button>
      }</For>
    </div>
    <label>Custom date and time
      <input required type="datetime-local" disabled={blocked()} value={local()}
        onInput={e => { setLocal(e.currentTarget.value); reset() }} />
    </label>
    <label>Repeat for this task
      <select disabled={blocked()} value={repeat()} onChange={e => { setRepeat(e.currentTarget.value); reset() }}>
        <option value="once">Once</option>
        <option value="daily">Daily</option>
        <option value="weekly">Weekly</option>
      </select>
    </label>
    <Show when={preview()}>{p => <>
      <p>{p().def.trigger.timezone} · {repeat() === 'once' ? 'Once' : 'Until this task is complete'}</p>
      <ul><For each={recurrencePreview(p().dates, p().def.trigger.timezone)}>{date => <li>{date.label}</li>}</For></ul>
      <Show when={repeat() !== 'once'}><small>The clock skips nonexistent times and uses the first repeated time.</small></Show>
      <Show when={prior}><small>After a change, enable alerts again on each device.</small></Show>
    </>}</Show>
    <Show when={error()}><p role="alert">{error()}</p></Show>
    <div class="dot-row">
      <button class="primary" disabled={blocked() || props.stale || !props.schedule.ready()}>
        {checking() ? 'Check in progress…' : preview() ? 'Save reminder' : 'Preview time'}
      </button>
      <button type="button" disabled={blocked()} onClick={props.close}>Close</button>
    </div>
  </form>
}

export function ReminderCard(props: PanelProps & { item: Reminder; label: string; compact?: boolean }) {
  const [history, setHistory] = createSignal<Occurrence[]>()
  const [error, setError] = createSignal('')
  const item = () => props.item
  const running = () => item().status === 'active'
  const blocked = () => props.schedule.pending() || !props.schedule.ready()
  const usable = () => running() || item().status === 'finished'
  const secondsLeft = () => left(item(), props.now)
  const change = (fn: (id: string, revision: number) => Promise<Reminder>) => {
    const { id, revision } = item()
    void props.schedule.change(() => fn(id, revision))
  }
  async function toggleAlert(id: string, revision: number) {
    if (item().deliveryEnabled) return intents.disableDelivery(id, revision)
    if (await notifications.requestPermission() !== 'granted') {
      throw Error('Your schedule is saved. Allow browser notifications to receive alerts on this device.')
    }
    return intents.enableDelivery(id, revision)
  }
  async function showHistory() {
    setError('')
    if (history()) return setHistory(undefined)
    try { setHistory(await intents.history(item().id)) }
    catch (err) { setError(String(err)) }
  }
  return <div class="reminder" data-feedback-private="">
    <div class="dot-row">
      <strong>{props.label}</strong>
      <Show when={!props.compact && active(item())}>
        <output class="countdown" aria-live="off">{duration(secondsLeft())}</output>
      </Show>
    </div>
    <p>{item().nextAt ? new Date(item().nextAt!).toLocaleString() : item().status}
      {item().pauseReason ? ` · ${item().pauseReason}` : ''}
      {item().definition.trigger.cron ? ' · repeats' : ''}
      {item().lastOutcome ? ` · ${item().lastOutcome}` : ''}
    </p>
    <Show when={active(item()) && !item().deliveryEnabled}><small>No alerts on this device.</small></Show>
    <div class="dot-row">
      <Show when={active(item())}>
        <button disabled={blocked()} onClick={() => change(running() ? intents.pause : intents.resume)}>
          {running() ? 'Pause' : 'Resume'}
        </button>
        <Show when={running() && !item().definition.task}>
          <button disabled={blocked()} onClick={() => change((id, rev) => intents.snooze(id, `${secondsLeft() + 300}s`, rev))}>+5 min</button>
        </Show>
        <button disabled={blocked()} onClick={() => change(toggleAlert)}>
          {item().deliveryEnabled ? 'Mute here' : 'Enable alerts here'}
        </button>
        <button disabled={blocked()} onClick={() => change(intents.cancel)}>Cancel</button>
      </Show>
      <Show when={usable()}>
        <button disabled={blocked()} onClick={() => change((id, rev) => intents.snooze(id, '10m', rev))}>Snooze 10 min</button>
      </Show>
      <button aria-expanded={!!history()} onClick={showHistory}>History</button>
    </div>
    <Show when={history()}>{rows => <ul>
      <For each={rows()} fallback={<li>No occurrences yet.</li>}>{row =>
        <li>{new Date(row.scheduledAt).toLocaleString()} · {row.outcome}
          {row.receipts.map(receipt => ` · ${receipt.status}`).join('')}</li>
      }</For>
    </ul>}</Show>
    <Show when={error()}><p role="alert">{error()}</p></Show>
  </div>
}

export function Timers(props: PanelProps & { paired: boolean; showHistory: boolean }) {
  const [seconds, setSeconds] = createSignal(25 * 60)
  const [draftId, setDraftId] = createSignal(`timer-${crypto.randomUUID()}`)
  const focus = createMemo(() => props.schedule.items().find(item => item.id === 'focus'))
  const independent = createMemo(() => props.schedule.items()
    .filter(item => item.id !== 'focus' && !item.definition.task && active(item)))
  const past = createMemo(() => props.schedule.items().filter(item => !active(item)))
  const disabled = () => props.schedule.pending() || !props.schedule.ready()
  const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone
  async function start(isFocus: boolean) {
    const def = definition(isFocus ? 'focus' : draftId(), { after: `${seconds()}s`, timezone })
    if (await props.schedule.save(def, isFocus ? focus() : undefined)) setDraftId(`timer-${crypto.randomUUID()}`)
  }
  return <aside class="dot-panel">
    <h2>Focus</h2>
    <Show when={focus() && active(focus()!)}>
      <ReminderCard item={focus()!} schedule={props.schedule} label="Focus session" now={props.now} />
    </Show>
    <DurationDial label="Draft duration" min={60} max={7200} value={seconds()} onChange={setSeconds}
      pending={props.schedule.pending()} />
    <div class="dot-row">
      <For each={[10, 25, 60]}>{minutes =>
        <button disabled={props.schedule.pending()} onClick={() => setSeconds(minutes * 60)}>{minutes} min</button>
      }</For>
    </div>
    <small>Ends around {zoned(props.now + seconds() * 1000, timezone)}</small>
    <Show when={props.paired} fallback={<p>Open the paired app to save timers and personal reminders.</p>}>
      <div class="dot-row">
        <button class="primary" disabled={disabled() || !!focus() && active(focus()!)} onClick={() => start(true)}>Start focus</button>
        <button disabled={disabled()} onClick={() => start(false)}>Add timer</button>
      </div>
      <For each={independent()}>{item =>
        <ReminderCard item={item} schedule={props.schedule} label={`Timer · ${item.definition.trigger.after}`} now={props.now} />
      }</For>
      <Show when={props.showHistory}>
        <h2>Past timers and reminders</h2>
        <For each={past()} fallback={<p>No past timers or reminders.</p>}>{item =>
          <ReminderCard item={item} label={item.definition.action.notify.title} schedule={props.schedule} now={props.now} />
        }</For>
      </Show>
    </Show>
  </aside>
}
