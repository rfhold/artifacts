# Build an Artifact shell app

Choose the shell that matches the entry component and any component imports. Each version pins its shell ID. Check `artifacts://shells` for the available catalog. The shell mounts the app. Supply source files and an entry path, without an HTML wrapper or mount call.

| Goal | Shell and entry | Tradeoff |
| --- | --- | --- |
| JSX with signals and typed helpers | `solid-v0`, `src/App.tsx` or `src/App.jsx` | Export a default component. Read signals with `value()`. |
| A template with component styles and reactive state | `svelte-v0`, `src/App.svelte` | Use Svelte 5 runes and `bind:value`. |
| Shared logic across shells | Either shell, `src/index.ts` or `src/index.js` | A library preview lists export names. Test behavior in a consumer. |

Keep the current shell for small revisions. A shell change does not convert source files. Both shells expose the same bridge, context, editor, geometry, navigation and configuration APIs.

## Choose dependencies

The builder uses fixed dependencies without network access. A `package.json` in the artifact cannot install packages.

- Solid accepts `solid-js` and its `/web`, `/store`, `/universal` and `/h` subpaths.
- Svelte accepts `svelte` and its `/store`, `/transition`, `/motion`, `/animate`, `/easing`, `/reactivity`, `/events` and `/attachments` subpaths. Leave `svelte/internal/*` to the compiler.
- Use `./` or `../` for files within the artifact. Relative imports resolve exact files, then extensions, then directory indexes. The extension order is `.ts`, `.js`, `.tsx`, `.jsx`, `.svelte`, `.json`.
- Use `import './style.css'` for global styles. The builder injects the CSS verbatim. It does not rewrite `url()` paths. Import images as data URLs, for example `import logo from './logo.svg'`. Image types: `.svg`, `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`.
- Use literal dynamic imports such as `import('./details.js')`. Avoid computed imports, `import.meta.glob`, `?raw`, public directories, Node modules, CDN imports and Vite asset or worker transforms.

For reuse, pin an artifact version under an import alias such as `ui`. `import { formatDate } from 'artifact:ui'` uses the `.` export or the entry. `import { formatDate } from 'artifact:ui/date'` requires a `date` export. The alias alone does not expose arbitrary files. Keep imports acyclic.

Across shells, every file from the other shell must be plain `.js` or `.ts`. Keep that code free of framework imports, CSS, images and JSON imports. For a portable widget, expose a JS factory that accepts a DOM node and returns a cleanup function. Use same-shell imports for components.

## Show a GLB model

Import `mountGlbViewer` from `shell:geometry`. Mount it in a DOM element with a defined height. `await viewer.setGlb(bytes, { signal })` accepts a `Uint8Array` with up to 64 MiB of self-contained GLB v2 data. The signal is optional. Call `viewer.fit()` to reset the camera and `viewer.setGlb(null)` to clear the mesh. Call `viewer.dispose()` when the element unmounts.

An optional second argument controls the preview palette. For example, `mountGlbViewer(host, { background: null, surface: '#456584', rim: '#f4f8ff' })` shows the host CSS through a transparent canvas and tints standard mesh materials with a light rim. Use a hex color for a solid background. Omit the options to keep the original model colors and dark backdrop.

## Show a model part by part

`shell:geometry` also exports a lower-level scene. It adds no gestures, so connect your own.

```js
import { boxOf, createScene, pullApart, readParts } from 'shell:geometry'

const parts = await readParts(bytes, { signal, name: 'model' })
const scene = createScene(host)
const away = pullApart(parts)
scene.set(parts, Object.fromEntries(Object.keys(parts).map(id => [id, { away: away[id] }])))
```

- `readParts` returns `{ id: part }` in millimetres, with Y up. Each part has `min`, `max`, `size` and `area`. `name` names a part whose node has no useful name.
- `splitParts(part, alone)` splits a single merged mesh by matching parts that were also exported alone. `sameShape(a, b)` compares two parts in place. `boxOf(parts)` gives their shared box. `footprint(parts, cell)` gives their shadow on the bed as cells.
- Give the host a size and `position: relative`. Set `scene.yaw`, `pitch`, `zoom`, `pull` (0 to 1), `cut` (0 to 1, or `null`) and `axis` (`'x'`, `'y'` or `'z'`), then call `scene.touch()`.
- `scene.pick(clientX, clientY)` returns `{ id, point }` or `null`. `scene.project(id, point)` returns the position in the host.
- All scenes share one WebGL context. A scene stops and frees its parts when its host leaves the page.

For an MCP resource, call `mcp.server(alias).readResource({ uri }, { signal })`. Select the item with the requested URI and `model/gltf-binary` MIME type. Decode its base64 `blob` with `Uint8Array.fromBase64`. The viewer takes bytes and does not fetch model URLs.

## Show a PDF

Import `mountPdfViewer` from `shell:pdf`. For MCP resources, verify the returned URI and `application/pdf` MIME type before decoding the base64 `blob`. Mount into an empty, visible element with a defined width and horizontal scrolling.

```js
const viewer = await mountPdfViewer(host, bytes, { signal, page: 1 })
viewer.setZoom(1.5)
const { current, total } = await viewer.search('shelf', 1)
```

Pages start at 1. Use `setZoom(1)` to fit the width. Search again with direction `1` or `-1` to move between matches. Call `viewer.dispose()` on teardown. Keep the viewer mounted while the document URI stays the same so background checks preserve selection and zoom.

Import `savePdf` from `shell:bridge`. In the Save button handler, call `await savePdf(bytes, 'instructions')` with already loaded PDF bytes. The host downloads `instructions.pdf`. Use a lowercase filename stem with letters, digits and hyphens.

Artifacts have no storage of their own. For a small preference such as the last view, call `remember('view', name)` and `await recall('view')` from `shell:bridge`. The host keeps up to 32 short strings per app in this browser.

To open with content instead of an empty page, call `keep(value)` from `shell:bridge` after each load and start from `await kept()`. It holds up to about 1 MB of plain JSON for the same build and browser session, and gives `undefined` otherwise. Mark kept data as old until live data arrives. Never let a control act on it.

A promoted version opens by itself in pages that are hidden or unused for 30 seconds. Call `navigation.setDirty(true)` while anything would be lost by a reload.

## Configure the root and its imports

`import { config } from 'shell:config'` exposes the root version's public JSON object, even inside a dependency. Keep secrets out of source and config. Use config for defaults such as `title`, `storeId` and `editable`. A config update replaces the whole object. Omit it to retain current settings.

`import { context } from 'shell:context'` exposes `artifactId`, `version`, `title`, `buildId`, `origin` and a `url` getter. Read `context.url` after route changes for the current artifact URL. Review the URL for private data before any export. Set `document.title` for a page-specific tab title.

For a `comments` import with a `conversations` store slot, call `context.store('comments', 'conversations')`. The result contains `storeId` and `alias`. Pass `alias` to `mcp.server(alias)`. Pass `storeId` to the tool. An absent map entry throws. Report the absent slot. Never substitute a broader alias. Imported code uses the root app's bindings.

## Start with a local Markdown draft

These entries need no MCP access. They keep the draft in memory across route changes. Set `config.editable` to `true` for edits. The editor selects the language from `path` and supports Markdown rich text and source modes. `onchange` receives text, not a DOM event.

### Solid: `src/App.tsx`

```tsx
import { createEffect, createSignal, onCleanup } from 'solid-js'
import { FileEditor } from 'shell:editor'
import { config } from 'shell:config'
import { navigation } from 'shell:navigation'

export default function App() {
  const initial = '# Welcome'
  const [text, setText] = createSignal(initial)
  const [route, setRoute] = createSignal(navigation.current())
  const stop = navigation.subscribe(next => setRoute(next))
  createEffect(() => navigation.setDirty(text() !== initial))
  onCleanup(() => {
    stop()
    navigation.setDirty(false)
  })
  return <main>
    <a href={navigation.href('/')}>Home</a>
    <p>Route: {route()}</p>
    <FileEditor path="README.md" value={text()} onchange={setText}
      readonly={config.editable !== true} />
    <button disabled={text() === initial} onClick={() => setText(initial)}>
      Discard draft
    </button>
  </main>
}
```

### Svelte: `src/App.svelte`

```svelte
<script>
  import { onMount } from 'svelte'
  import { FileEditor } from 'shell:editor'
  import { config } from 'shell:config'
  import { navigation } from 'shell:navigation'

  const initial = '# Welcome'
  let text = $state(initial)
  let route = $state(navigation.current())
  $effect(() => navigation.setDirty(text !== initial))
  onMount(() => {
    const stop = navigation.subscribe(next => { route = next })
    return () => {
      stop()
      navigation.setDirty(false)
    }
  })
</script>

<main>
  <a href={navigation.href('/')}>Home</a>
  <p>Route: {route}</p>
  <FileEditor path="README.md" bind:value={text} readonly={config.editable !== true} />
  <button disabled={text === initial} onclick={() => { text = initial }}>
    Discard draft
  </button>
</main>
```

`setDirty(true)` requests a host exit prompt. It neither saves data nor blocks route changes. For multiple files, keep drafts by path. Derive one app-wide dirty flag from all drafts. On save, advance the baseline only after the store confirms the write. Preserve any newer edits. A read-only editor still needs read-only permissions for actual access control.

## Route within the host

`navigation.subscribe` calls the listener immediately and on changes such as Back and Forward. `navigation.current()` returns the artifact-relative path plus any fragment. Use `navigation.href('/guide.md')` for links. Use `navigation.push('/guide.md')` for a new history entry. Use `navigation.replace('/')` for corrections. The shell preserves the host prefix and query.

Start routes with one `/`. Avoid query strings, dot segments and backslashes. Encode each dynamic segment with `encodeURIComponent`. Handle malformed escapes and unknown IDs with a recoverable view. For external links, use `<a href="https://example.com" target="_blank" rel="noopener noreferrer">View product</a>`.

## Add data only where the UI needs it

Static content needs no bridge. A public reader can show content without write controls. For account-only actions, explain the sign-in requirement. Separate an access failure from an empty list. Neither a UI flag nor an alias proves permission. The host checks each operation against the app's bindings and the visitor's rights.

Use a Configuration launch or the promoted URL for MCP. A raw build preview lacks the launch bridge. This helper needs `find_records` on the `artifacts` alias and a `todos` collection in `config.storeId`.

```js
import { mcp } from 'shell:bridge'
import { config } from 'shell:config'

export async function loadTasks(signal) {
  await mcp.ready()
  if (!mcp.servers().includes('artifacts')) throw Error('No artifacts connection')
  if (!config.storeId) throw Error('No task store')
  const server = mcp.server('artifacts')
  const tasks = []
  let cursor = ''
  do {
    const result = await server.callTool({
      name: 'find_records',
      arguments: { storeId: config.storeId, collection: 'todos', cursor },
    }, { signal })
    if (result.isError) throw Error(result.content?.[0]?.text || 'Task query failed')
    const page = result.structuredContent
    for (const row of page.records) {
      tasks.push({ ...JSON.parse(row.fieldsJson), id: row.key.id, revision: row.revision })
    }
    cursor = page.nextCursor
  } while (cursor)
  return tasks
}
```

Create an `AbortController` per load. Pass `controller.signal` to `loadTasks`. Catch rejections from the bridge and the helper. Ignore results and errors after abort. Abort the previous load on a route change. In Solid, register `onCleanup(() => controller.abort())`. In Svelte, return `() => controller.abort()` from a synchronous `onMount` callback. Destroy widget attachments and instances on teardown.

For occasional updates, offer Refresh. For live views, use `server.listen({ notifications: { resourceSubscriptions: [uri] } }, { signal })` with an authorized resource URI. Consume the stream with `for await`. Reload the relevant data on a notice. Keep the last successful view on disconnect. Offer a retry. For event details, use `server.streamEvents(event, { signal })` instead. The notification recipe below shows the `event` shape. If replay reports `truncated`, reload from the store.

Use `server.readResource({ uri }, { signal })` for a known resource. For discovery, the bridge offers `server.discover()`, `listTools()`, `listResources()`, `listResourceTemplates()` and `listEvents()`. Each operation needs its own grant. A fixed tool call does not require tool discovery.

## Offer device notifications

Use Web Push when the user needs alerts after the app closes. It requires an installable promoted app, a signed-in device, HTTPS outside localhost and `events/stream` access for the target. On iOS and iPadOS, use the Home Screen app.

Check `standalone()` from `shell:bridge` and `await notifications.permission()` before you show the option. Handle `unsupported` and `denied`. Use `await notifications.listSubscriptions()` for the device's current rules. Call this helper from an explicit button action:

```js
import { notifications } from 'shell:bridge'
import { config } from 'shell:config'

export async function setTaskAlerts(enabled) {
  const id = 'new-todos'
  if (!enabled) return notifications.unsubscribe(id)
  if (!config.storeId) throw Error('No task store')
  if (await notifications.requestPermission() !== 'granted') {
    throw Error('Browser permission required')
  }
  await notifications.subscribe({
    id, server: 'artifacts',
    event: {
      name: 'record.created',
      arguments: { storeId: config.storeId, collection: 'todos' },
    },
    notification: {
      title: 'New task', body: 'Open the task list for details.',
      url: '/todos/{{recordId}}', tag: 'todo-{{recordId}}',
    },
  })
}
```

Disable the button until the request settles. Reflect success only after the subscription. Surface a decline without another prompt. Keep lock-screen text private. Handle the local task route even if the task no longer exists. Turn off only the selected rule. A device disconnect affects more than one preference.

## Build a live interface

For an app that fills the screen, prefer `shell:dots`; see `packages/dot/README.md`. For ordinary panels, import `shell:dot` and put `data-dot` on the themed container. Both UI shells offer `shell:controls`, `shell:charts` and `shell:live`. Keep unavailable values distinct from zero. Disable controls while data is stale. After a timeout, read the target again before offering another action.

## Schedule a reminder

Use `intents` from `shell:bridge` on a signed-in promoted app. Create from the person's tap, without a confirmation step. The host shows the browser's permission prompt if it is still unanswered. The reminder reaches every device where that person has allowed notifications. Re-read the revision after each change.

```js
const definition = {
  id: 'break',
  trigger: { after: '30m' },
  action: { notify: { title: 'Take a break', url: '/' } },
}
const saved = await intents.create(definition)
```

Use `intents.preview(definition)` to list upcoming dates for a repeat. Use `intents.inspect(id)` and `intents.history(id)` for status. `intents.cancel(id, revision)` ends the schedule. Add `server: 'artifacts'` and `task: { storeId, collection: 'todos', id }` to tie a reminder to an open task. Declare `get_record` and the exact store prefix. If `notifications.permission()` is `denied`, say that this device stays silent.

## Package a server

For a headless server select `mcp-v1` with entry `artifact.json`. For a UI keep its entry. Declare standalone handlers in the ABI 1 manifest:

```json
{"abi":1,"external":false,"tools":[{"name":"count","description":"Count characters","inputSchema":{"type":"object","properties":{"text":{"type":"string","maxLength":512}},"required":["text"],"additionalProperties":false},"handler":"server/count.js"}]}
```

In `server/count.js` use `export default async function(ctx, input) { return { count: [...input.text].length } }`. The worker has no ambient network or filesystem access. Use the app's `self` binding with `tools/call` and `count` after promotion. For another artifact use `endpoint:<UUID>` for pure handlers. External clients require explicit publication, separate endpoint OAuth and view access. Keep server source, skill files and manifests free of credentials.
