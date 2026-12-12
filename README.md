# Artifacts

## Run locally

```sh
docker compose up -d --build
```

Open [localhost:8080](http://localhost:8080). The Rust service serves the SPA and
gRPC-Web. Compose bootstraps a single Garage node, key and `artifacts` bucket
and starts PostgreSQL 18 with PGMQ and a separate builder. Both HTTP listeners
bind to loopback on the host: `ARTIFACTS_PORT` (8080) for configuration and
`ARTIFACTS_RUNTIME_PORT` (8081) for built artifacts. Credentials in Compose are for local development.
`docker compose down` keeps the database and object volumes.

On every boot the service applies pending SQLx migrations from `migrations/`
before listening. Add numbered forward-only `.sql` files; leave applied files
intact. Queries run at runtime; building requires no database.

The [StorageService](proto/artifacts/v1/storage.proto)
stores one revision-checked JSONB document per artifact, store or MCP server
under the default user. Relational records and schemas live in store documents.
The editor fetches file bytes from Garage by SHA-256 on demand. RPC messages
are limited to 64 MiB. Unreferenced blobs are retained. Previous browser-local
data is not imported.

## Launch the examples

With Compose on its default ports, run `pnpm --dir web install --frozen-lockfile`
and `pnpm --dir web examples`. The installer prints configuration-hosted
launch URLs. It skips assigned origins. New consumers share the example
libraries' stores, but each consumer has its own application data.
The examples are ordinary editable artifacts, each built and promoted on a
separate `example-*.localhost:8081` origin.

- [MCP Inspector](examples/inspector/src) has full access to the built-in
  Artifacts MCP, including management tools. Select a bound server to inspect
  capabilities, call tools, read resources, subscribe, or stream events.
- [Todo](examples/todo/src) uses Solid and the **Example Todo** store.
- [Feedback](examples/feedback/src) exports a feedback dialog and hosts the
  inbox, triage notes and HTML snapshot viewer.
- [Comments](examples/comments/src) exports inline conversations and hosts
  the cross-artifact conversation browser.
- [Blog](examples/blog/src) uses Svelte and the **Example Blog** store.
  Both data examples can list stores, find records and write batches within
  their respective store grants.
- [Docs](examples/docs/src) uses Svelte and **Example Docs**, an object store.
  Run `pnpm --dir web examples --docs-only` for Docs and its two dependencies.
  The installer copies [starter documents](examples/docs/content) into the
  store once. File changes go straight to the store without an artifact build.
  The file tree, search, breadcrumbs and file actions belong to this artifact.

To try all five apps alongside older examples, run
`pnpm --dir web examples --composition`. This uses separate stores and
`http://composition-{docs,blog,todo,comments,feedback}.localhost:8081/` origins.
Anyone with access to the standalone inboxes can see their contents and use
their management grants. Comment names are display names, not verified identities.

To inspect a remote server, open the Inspector artifact in **Settings**, choose
**Bind server**, select a connection, enter an alias and grant operations.
Save, promote, then **Launch**. No connections are bound implicitly.

## Connect an MCP server

In [MCP servers](http://localhost:8080/connections), save an HTTP endpoint,
choose **OAuth with dynamic client registration (DCR)** and optionally set
space-separated scopes. Leave the field blank to use the Bearer challenge's
scopes, then fall back to all scopes advertised by the protected resource.
If neither provides scopes, the provider decides. Explicit scopes override
discovery. Reauthorize existing connections to request newly discovered scopes.
Reopen the saved server, click **Authorize**, approve in
the new tab, then **Test connection** to perform an MCP handshake. For public
endpoints choose **None** and test directly. The server accepts configured
private and local addresses. From Compose, `localhost` refers to the web
container; use `host.docker.internal` for services on the Docker host.

The provider must support public DCR clients, authorization code and PKCE S256.
The callback defaults to `http://localhost:8080/oauth/callback` (follows
`ARTIFACTS_PORT`). Set `OAUTH_CALLBACK_URL` to an absolute URL at that path
if the browser uses a different address. Authorization links expire after
ten minutes. Expired credentials refresh on use if a refresh token was granted.
Disconnect removes local credentials and pending authorization. Editing the URL,
authentication mode or scopes, or deleting the server, also clears them.

The web service encrypts OAuth secrets in Postgres with a generated AES-256 key.
Preserve the `oauth-key` volume alongside the database. A standalone server uses
`OAUTH_KEY_PATH` (default `.oauth.key`). The configuration site assumes a trusted
personal instance; anyone with access can add servers. CIMD is deferred.

## Build and publish

1. In [Origins](http://localhost:8080/origins), add `http://blog.localhost:8081`.
2. [Create an artifact](http://localhost:8080/artifacts/new) and choose the origin and shell.
3. **Preview** builds the saved version and opens `/builds/{build-id}/` in a tab.
   **Promote** builds if needed and switches `/` to the successful bundle.
   View stdout, stderr, attempts and status in **Builds**.

An origin is an artifact-level setting, independent of source versions. Each
host and port belongs to at most one artifact. Change or clear the assignment
in Settings. Unknown hosts and unassigned origins return 404. For external
domains, point DNS at a reverse proxy, terminate TLS there and preserve the
public `Host` (including any nondefault port) when forwarding to the **runtime**
listener. Route the configuration domain separately to 8080. Registering an
origin does not provision certificates or DNS.

Saving a version does not enqueue work. Build requests and queue messages
commit together in PostgreSQL. Workers claim PGMQ messages with renewable
visibility, retry infrastructure failures up to three attempts, and run one
compiler at a time. Scale with `docker compose up -d --scale builder=2`.
The compiler runs as an unprivileged process with cleared environment, blocked
socket creation, a temporary workspace and fixed shell dependencies. Limits:
128 modules, 2048 files, 64 MiB each for source and output, 2 MiB compiler logs,
60 CPU seconds and 120 seconds wall time per attempt.

The digest covers the shell sources and lockfile, builder script, Dockerfile
with pinned Node image, entry, sorted source hashes, root configuration and resolved import graph.
Successful outputs are shared across versions, artifacts and workers via
PostgreSQL and Garage. Rebuild bypasses completed results. Each attempt uploads
to a distinct prefix and writes its manifest last. Only the latest pending
promotion can activate a successful build. Failed and cancelled builds leave
the live bundle in place. Unreferenced Garage objects are retained.

## Imports and libraries

Choose **TypeScript library** to start with `src/index.ts`. A `.ts` or `.js`
entry previews the module's exported names. Applications can also export files.
In Settings, add an import, choose an artifact and pin a version (defaults to
the promoted version, otherwise latest). Give it an alias, for example `ui`.

```ts
import { greet } from 'artifact:ui'
import { formatDate } from 'artifact:ui/date'
```

The first import uses the dependency's entry or its `.` export. The second
requires a `date` export mapped to a file in the pinned version. Components
require the same shell; plain JS/TS can cross shells. Imports are bundled at
build time. Dynamic imports require literal paths. CSS imports inject styles
without rewriting URLs. Historical pins prevent deletion of referenced artifacts
and the server rejects circular dependencies.

### Store requirements

An application can expose a library through its `.` export and keep a
separate entry for its own UI. In **Settings → Exports**, declare the
stores that consumers must supply. For example:

```json
{
  "notes": {
    "kind": "relational",
    "collections": ["notes"],
    "access": ["create", "read", "update"]
  },
  "attachments": { "kind": "objects", "access": ["create"] }
}
```

Under **Imports**, choose the version, review its access and map each slot
to a compatible store. **Upgrade** selects a newer promoted version and
clears the mappings for review. Save and promote the consumer to activate it.
The MCP `create_artifact` and `update_artifact` tools also accept `exports`,
`requirements` and `imports`. Each import pin contains `artifactId`, `version`,
a copy of the dependency's `requirements` and `bindings` from slot to store ID.
Pins without requirements need only the ID and version.

`shell:context` exposes the root artifact's `artifactId`, `version`, `title`,
`buildId`, `origin` and current public `url`. Configuration previews also use
the public route. Feedback records the selected version separately.
For a direct import named `ui`:

```js
import { context } from 'shell:context'
import { mcp } from 'shell:bridge'

const { alias, storeId } = context.store('ui', 'notes')
const server = mcp.server(alias)
await server.callTool({ name: 'find_records', arguments: {
  storeId, collection: 'notes',
  filters: [{ field: 'artifactId', comparison: 1, valueJson: JSON.stringify(context.artifactId) }]
} })
```

The server checks each `dep.<import>.<slot>` call against the launch's
consumer and immutable pin. Relational collections need a string `artifactId`
property. Use the equality filter above for reads. For `write_batch`, prefix
record IDs with `<artifactId>:` and set `fieldsJson.artifactId` to the same
consumer ID. Object keys start with `<artifactId>/`. Use `read_object` or
`put_object`. Omit `expectedRevision` for creates; supply it for updates.
These grants exclude deletes, unscoped queries and event streams.
All code in the consumer shares its grants, including any separate MCP
bindings. The library's own management grants stay with its standalone app.

### Embed Feedback and Comments

Pin the examples as `feedback` and `comments`. Map their slots to the
corresponding example stores. The [Feedback](examples/feedback/stores.json)
and [Comments](examples/comments/stores.json) manifests describe the schemas.

```js
import { createFeedback } from 'artifact:feedback'
import { createComments } from 'artifact:comments'

const feedback = createFeedback({ binding: 'feedback' })
feedbackButton.onclick = () => feedback.open()
const comments = createComments({ binding: 'comments' })
const page = comments.attach(article, {
  resource: { id: docId, title, path: '/guides/install', scopes: ['project:docs'] },
  selector: '[data-comment-id]',
  getAnchor: element => element.dataset.commentId
})
commentsButton.onclick = () => comments.openPanel({ resourceId: docId })
```

Use stable, unique anchor IDs within each resource. Call `page.destroy()`
when the resource changes. Call both libraries' `destroy()` methods on teardown.
Use `openPanel()` for all threads in the consumer, or pass `pathPrefix`,
`scope` or `resourceId` to filter them. These filters control the view.
Docs uses file paths, heading IDs and block text hashes. A rename or text
change can leave a thread without its original anchor.

Feedback captures the current URL and a static HTML copy when the dialog
opens. It uploads the copy on submission. Mark private regions with
`data-feedback-private`. The copy excludes form values, scripts and embedded
media. The inbox reconstructs a script-free preview in a sandbox.
Object and record writes are separate. A failed record write can leave an
unreferenced snapshot.

## Bundled shells

The configuration site (`web/`) and each shell are separate Vite applications
with independent dependency pins, lockfiles and builds. Compose packages their
outputs in the same server image. Open the standalone starter pages at
[Solid v0](http://localhost:8080/shells/solid-v0/) or
[Svelte v0](http://localhost:8080/shells/svelte-v0/).

`ArtifactService.ListShells` exposes the compile-time catalog in `src/shells.rs`.
Choose a shell on creation or in Settings. Each saved version pins its exact
shell ID. Solid v0 accepts `.tsx` and `.jsx`; Svelte v0 accepts `.svelte`.
Switching shells keeps existing files and offers a starter if no compatible
entry exists. The standalone pages render the bundled starters, not saved edits.
For incompatible API changes, add a new package under `shells/`, register a
new ID and bridge version, and bundle its build alongside previous releases.

### Editor, configuration and navigation

Both shells expose the same [file editor](packages/editor) as the web app.
The path selects the language. Markdown supports rich text and source modes.
For Svelte, bind `value`; for Solid, pass `value` and `onchange`.

```svelte
<script>
  import { FileEditor } from 'shell:editor'
  import { config } from 'shell:config'
  import { navigation } from 'shell:navigation'

  let text = $state('# Welcome')
</script>

<FileEditor path="README.md" bind:value={text} readonly={config.editable === false} />
<a href={navigation.href('/guide.md')}>Guide</a>
```

Set **Settings → Artifact configuration** to a public JSON object, or pass
`config` to `create_artifact` or `update_artifact`. An update replaces the
whole object; omit it to retain the current value or send `{}` to clear it.
The compiler bundles the root version's settings, including for imported code.
Keep secrets out of this object. Bindings control access.

Docs uses `title`, `storeId`, `root` (optional folder), `home` (relative to
the root, default `README.md`) and `editable`. To connect another store,
change both `storeId` and the `artifacts` binding's `artifacts://stores/{id}/`
prefix. For read-only access, set `editable` to `false` and remove `put_object`,
`move_object` and `delete_object` from the binding. A folder root limits the
view, not the grant.

`navigation.current()` returns the artifact-relative route. Use `push` to add
a history entry, `replace` to update it and `subscribe` to follow route changes.
The subscription returns a cleanup function. `href` produces a link for the
current host. Call `navigation.setDirty(true)` to request confirmation before
leaving a launch, then clear it after saving or discarding all drafts.
Docs keeps unsaved drafts in memory across file navigation.
A launch URL such as `/launch/{id}/guides/authoring.md?version=2`
opens the file in that version of the app. The store still serves current content.

## Development

The Svelte configuration SPA is in [`web`](web/). With Compose running on
the default port, Vite proxies RPCs and shell pages to it. Run from `web/` with pnpm 11:

```sh
pnpm install --frozen-lockfile
pnpm dev
pnpm storybook
```

Run the two servers in separate terminals. `pnpm check`, `pnpm build` and
`pnpm build-storybook` check types and build the SPA and component catalog.
Shared controls, stories and design tokens live in `web/src/lib/ui`.

Artifacts use the object store file tree and editor. Each save appends an immutable
snapshot of the files, shell, title and entry path. The editor opens
the latest snapshot. Promote any saved version to make it the default for launches;
promoting an older version preserves newer work.
In the store explorer at `/stores`, create folders by saving
a slash-separated file path. Binary files support replacement and download.
For relational stores, define collections, fields, indexes and relationships in
Edit schema. Click a table cell to edit the row or a record ID to open its form.
Both schema and record forms offer JSON mode. Schema updates must be compatible
with existing records and references. Enable **Relationship** on a string or
string array field to define its name, target collection, cardinality and
optional inverse name. For example, the store schema can declare:

```json
{
  "relationships": [{
    "name": "author", "fromCollection": "posts", "fromField": "authorId",
    "toCollection": "authors", "cardinality": "many-to-one", "inverse": "posts"
  }]
}
```

`posts.authorId` holds the author record ID. Opening an author derives its
`posts` from that field. Reverse traversal is always available. Omitting
`inverse` defaults to `<fromCollection>.<name>` (`posts.author` here).
One-to-many and many-to-many use distinct ID arrays;
one-to-one and one-to-many limit a target to one source. Clear references
before deleting the target record.
Serve `web/dist` at the origin root and fall back to `index.html` for SPA
navigation under `/artifacts`, `/origins`, `/connections` and `/stores`.

## RPC draft

Check the [protobuf contracts](proto/artifacts/v1) from the repository root:

```sh
buf format -d --exit-code
buf lint
buf build
buf generate
```

## One API, two clients

The Svelte host uses TanStack Query over a generated gRPC-Web client. Run
`buf generate` after installing the web dependencies; Cargo generates tonic
bindings with `protoc` at build time. The web and MCP interfaces share Rust
handlers and resolve the same
stable default user on the server. Anyone with access can operate it. Scope
persisted data, grants, cursors and launches by that internal user;
never take an owner ID from a request. OAuth is for outbound connections only.

| Contract | Responsibility |
| --- | --- |
| [ArtifactService](proto/artifacts/v1/artifact.proto) | Discover shells, promote snapshots and open/close launches. Snapshot CRUD uses StorageService. |
| [BuildService](proto/artifacts/v1/build.proto) | Request, watch and cancel builds, page history and logs, manage origins. |
| [ConnectionService](proto/artifacts/v1/connection.proto) | Register remote HTTP MCP servers, start DCR authorization, inspect progress and disconnect. |
| [BridgeService](proto/artifacts/v1/bridge.proto) | Discover capabilities, call tools, browse resources and URI templates, listen for changes and stream events. |
| [StoreService](proto/artifacts/v1/store.proto) | Manage relational and object stores through one interface. |

Both kinds share store discovery, configuration and lifecycle. Relational
stores support PostgreSQL record queries, reference fields and atomic batches. S3 object
stores support prefix listing, whole-object reads, puts, moves and deletes.
`move_object` takes `key`, `destination` (a new path in the same store) and
`expectedRevision`. It rejects stale revisions and occupied destinations. Object
payloads must fit in one RPC.

## MCP bridge

The read-only registry entry `artifacts` dispatches in process to the same
catalog served at `http://localhost:8080/mcp`. Discover tool names and argument
schemas with `tools/list`. Resources include `artifacts://shells`,
`artifacts://artifacts`, `artifacts://connections`, `artifacts://stores` and
`artifacts://stores/{id}/collections/{collection}/records/{recordId}`.
Object bytes use base64. PostgreSQL notifications drive resource updates.

`/launch/{artifactId}` opens the active build. Add `?version=N` to select a
successful build of a saved version. The promoted URL opens directly with
the active version's MCP bindings. Anyone who can reach it can use those
bindings as the default user, including management tools granted to Inspector.
Only the raw `/builds/{id}/` preview needs a Configuration launch for MCP.
A Configuration launch pins its build, origin and versioned bindings
for up to eight hours. Changing the origin revokes existing launches.
The host checks the sandboxed frame window and opaque origin, then transfers a dedicated port.
Historical builds also use an opaque sandbox so they cannot use the promoted host's browser session.

Use `<a href="https://example.com" target="_blank" rel="noopener noreferrer">View product</a>`
for external links. A click opens a normal tab without giving the destination
access to the opener. The artifact remains sandboxed.

The frame sees aliases; only the host sends launch handles to `BridgeService`.
The server checks allowed operations, optional tool names and resource URI
prefixes. Empty operation lists grant nothing. Imports run with the importing
artifact's bindings.

```ts
import { mcp } from 'shell:bridge'

await mcp.ready()
const server = mcp.server('artifacts')
const { tools } = await server.listTools()
const result = await server.callTool({ name: 'list_stores', arguments: {} })
const controller = new AbortController()
for await (const message of server.listen({
  notifications: { resourceSubscriptions: ['artifacts://stores'] }
}, { signal: controller.signal })) {
  console.log(message.method, message.params)
}
```

`mcp.servers()` lists aliases. The [SDK](shells/bridge/index.mjs) also offers
discovery, resource and template listing, reads, event listing and event
streams. `request` and `stream` accept supported MCP method names. The host
caches reads per launch and alias for five seconds, invalidates on notifications
and tool calls, and cancels pending requests on close. Tool failures can return
`isError`; transport failures reject the request. The server negotiates MCP
2026-07-28 or a legacy initialization and keeps OAuth credentials server-side.

## Install Todo and enable notifications

1. For a fresh local installation, run `pnpm --dir web examples`.
   To upgrade the original unmodified v1 example, run `pnpm --dir web examples --upgrade-todo`.
2. Open `http://example-todo.localhost:8081/`. Install it using the browser's
   install command. On iOS/iPadOS 16.4+, add it to the Home Screen first.
3. Select **Notify me about new tasks** and grant notification permission.
   Close the app and create a task from another launch or the store editor.
   The notification links to the new task. Turn the preference off in Todo,
   disconnect that device, or reset browser sessions in artifact settings.

In **Settings → Appearance**, set a page title, theme color, background and
icon independently of installation. Each version stores these in `appearance`
(`pageTitle`, `themeColor`, `backgroundColor`, `icon`). Defaults are the
artifact title, `#162235`, white and the platform icon. Changes to `document.title`
update the browser tab. Add an SVG, PNG or WebP under `assets/` and enter its
path to generate the favicon, Apple touch icon, install and notification icons.
Use rasters up to 2048 × 2048 (4 MiB) or simple SVG paths (256 KiB).
Convert text to paths and avoid filters, masks, patterns and embedded images.
Missing or unreadable files fall back to the platform icon.

To enable installation, choose a name and display mode under **Progressive
web app**, save and promote. While open, the shell checks for promotions
every minute and on resume or reconnect. It downloads the new build into
the browser cache before offering **Refresh** or **Later** (30 minutes).
Browsers can suspend background tabs. Reloading requires a connection.
Grant **Stream events** for notification rules.
Use the same assigned origin for browsing, installation and notifications.
Use HTTPS outside localhost.

The platform starts a browser session automatically on the promoted URL.
It reuses a host-only HttpOnly cookie for up to one year. **Reset browser
sessions** removes sessions and notification rules. A new visit starts a new
session. Only installable versions expose a manifest and service worker.
The platform page runs
the active build in an opaque sandbox and brokers requests under that build's
bindings. Reload after promotion. The app identity and device preferences
survive promotions; changing origins revokes access. The ordinary runtime
host still supports historical previews. Installation requires a network
connection to load app data and code.

## Store events and Web Push

PostgreSQL records committed changes for 30 days, including changes from the
editor, RPCs and MCP. `events/list` describes `record.created`, `record.updated`,
`record.deleted`, the equivalent `object.*` events and `schema.updated`.
Events carry `id`, `timestamp`, `name`, `storeId`, `before`, `after`,
`changedFields` and, where applicable, `collection` and `recordId` or `key`.
Object events contain metadata, not file contents.

```ts
import { mcp, notifications } from 'shell:bridge'

const event = {
  name: 'record.created',
  arguments: { storeId, collection: 'todos' },
}

// Call from a button in the installable app.
async function enable() {
  if (await notifications.requestPermission() !== 'granted') return
  await notifications.subscribe({
    id: 'new-todos', server: 'artifacts', event,
    notification: {
      title: 'New todo', body: '{{after.title}}',
      url: '/todos/{{recordId}}', tag: 'todo-{{recordId}}',
    },
  })
}

await mcp.ready()
for await (const { method, params } of mcp.server('artifacts').streamEvents(event)) {
  if (method === 'notifications/events/event') console.log(params.event)
}
```

Omit `cursor` for new events, pass `null` for retained history or resume with
the last opaque cursor. `maxAgeMs` bounds replay. Reconcile from the store if
the stream reports `truncated`. Use `arguments.where` for the same server-side
filter in either API. For example, on `record.updated`, use
`{ field: 'completed', op: 'changedTo', value: true }`. Other operators:
`eq`, `ne`, `lt`, `lte`, `gt`, `gte`, `in`, `notIn`, `contains`, `changedFrom`,
`exists`, `missing`, `changed` (last three omit `value`). Combine filters with
`{ all: [...] }`, `{ any: [...] }` or `{ not: ... }`. Comparisons use the
new field value, or the old value for deletions. With restricted store access,
specify a `storeId` covered by the binding's `artifacts://stores/{id}/` prefix.

Use `await notifications.permission()`, `listSubscriptions()`, `unsubscribe(id)`
or `unsubscribeAll()` on the notifications SDK. Rules belong to one browser
installation. Templates substitute scalar fields, and click URLs stay local.
For a remote server use its binding alias, event name and provider arguments.
The server reconnects with the last persisted cursor, refreshes OAuth as needed
and resumes live on truncation. Remote delivery requires a cursor-bearing
event stream. The app need not stay open.

Set `VAPID_SUBJECT` to an operator `mailto:` or HTTPS contact and preserve
the `oauth-key` volume, which holds `.vapid.key` alongside the OAuth key.
The web process encrypts Web Push messages for Google, Mozilla, Apple or
Windows push services. PGMQ retries transient failures up to five total
attempts. Delivery IDs are retained for 30 days; interrupted sends can repeat.
Expired endpoints require a fresh opt-in. Browser and OS policies determine
when notifications appear.

## Production

Pushes to `main` and incoming runs use [Tekton](.tekton/artifacts.yaml)
to build amd64 and arm64 images for the web server, isolated builder and
CloudNativePG 18 with PGMQ. The shared manifest tasks pass three digests
to `service-pulumi-up-v1` for the existing `artifacts` project, `prod` stack.
There is no preview stack or test stage. Run checks locally before pushing.

The [Pulumi program](infra/pulumi/index.ts) uses the Pantheon `ingress/default-gateway`.
Point both DNS names at that gateway and attach certificates covering:

- `artifacts.holdenitdown.net`: configuration, gRPC-Web, `/mcp` and OAuth callback.
- `*.artifacts.holdenitdown.net`: runtime origins and installed apps. Register
  a single-label HTTPS origin such as `https://todo.artifacts.holdenitdown.net`.

All users who can reach the configuration host have default-owner access.
Production starts with its own database and bucket. CloudNativePG runs daily
backups to a separate bucket with 30-day retention. Preserve the `artifacts-keys`
claim alongside database backups to retain OAuth and Web Push keys.
Only the web pod mounts it. The builder uses a separate temporary filesystem
and drops to UID 65534 for compilation.

## Conventions

IDs, revisions and cursors are opaque. Empty cursors start or end pagination;
reuse subsequent cursors with the same query. Zero limits select bounded server
defaults. Reject stale writes with `ABORTED`. JSON strings carry lossless JSON,
not JavaScript numbers coerced through `google.protobuf.Struct`.
