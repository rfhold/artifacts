# Artifacts

The [project website](website/) uses Cloudflare Workers Static Assets at `artifacts.rholden.dev`.
From `website/`, run `pnpm install --frozen-lockfile`, then `pnpm dev` for a local preview or `pnpm build` for a production build.
`pnpm run deploy` uses the Cloudflare CLI (`cf`) to publish the site.

## Run locally

Configure an Authentik confidential OIDC client with the exact redirect
`http://localhost:8080/auth/callback`, RS256 signing, S256 PKCE and
`client_secret_post`. Set `OIDC_ISSUER`, `OIDC_CLIENT_ID` and
`OIDC_CLIENT_SECRET` for Compose. The issuer must be reachable from the
browser and the web container. Set `ARTIFACTS_ORIGIN` to the canonical
configuration origin if you change it. Use HTTPS outside loopback.

Before upgrading an existing PGMQ installation, drain the old queues with
the previous release and stop its processes. Migration 0020 blocks while
legacy build messages or unfinished builds remain.

```sh
docker compose up -d --build
```

Open [localhost:8080](http://localhost:8080). The Rust service serves the SPA and
gRPC-Web. Compose bootstraps a single Garage node, key and `artifacts` bucket
and starts PostgreSQL 18, NATS with JetStream and a separate builder. Both HTTP listeners
bind to loopback on the host: `ARTIFACTS_PORT` (8080) for configuration and
`ARTIFACTS_RUNTIME_PORT` (8081) for built artifacts. Credentials in Compose are for local development.
`docker compose down` keeps the database and object volumes.

On every boot the service applies pending SQLx migrations from `migrations/`
before listening. Add numbered forward-only `.sql` files; leave applied files
intact. Queries run at runtime; building requires no database.

The [StorageService](proto/artifacts/v1/storage.proto)
stores one revision-checked JSONB document per artifact, store or MCP server
with a server-assigned principal. Use StoreService for all store data and
schema operations. Raw document access is disabled for stores.
The editor fetches file bytes from Garage by SHA-256 on demand. RPC messages
are limited to 64 MiB. Unreferenced blobs are retained. Previous browser-local
data is not imported.

## Launch the examples

Sign in and supply the localhost session cookie (`name=value`) in
`ARTIFACTS_COOKIE` for the installer process. Set `ARTIFACTS_FEEDBACK_REVIEWER`
to an individual user ID to grant inbox access and triage permissions.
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
their management grants. Comments records the authenticated author ID on each
message. A new thread defaults to private. Shared replies inherit the thread's
visibility and require access to the referenced artifact.

To inspect a remote server, open the Inspector artifact in **Settings**, choose
**Bind server**, select a connection, enter an alias and grant operations.
Save, promote, then **Launch**. No connections are bound implicitly.

## Connect an MCP server

In [MCP servers](http://localhost:8080/connections), save an HTTP endpoint,
choose **OAuth (client metadata or dynamic registration)** and optionally set
space-separated scopes. Leave the field blank to use the Bearer challenge's
scopes, then fall back to all scopes advertised by the protected resource.
If neither provides scopes, the provider decides. Explicit scopes override
discovery. Reauthorize existing connections to request newly discovered scopes.
Reopen the saved server, click **Authorize**, approve in
the new tab, then **Test connection** to perform an MCP handshake. For public
endpoints choose **None** and test directly. The server accepts configured
private and local addresses. From Compose, `localhost` refers to the web
container; use `host.docker.internal` for services on the Docker host.

The provider must support authorization code with PKCE S256 and either
dynamic registration or client ID metadata documents (CIMD). On HTTPS,
Artifacts prefers CIMD when advertised. It serves its own client document at
`/oauth/client-metadata.json`. If a provider cannot fetch that document but
advertises a registration endpoint, select **Force DCR (skip client metadata)**
on the connection, save it, and start a new authorization. MCP connection
tools expose the same option as `forceDcr`. The option applies to new flows.
Dynamic registration sends `application_type: web` for HTTPS callbacks and
`application_type: native` for local HTTP callbacks.
Each user authorizes a shared server separately.
The callback defaults to `http://localhost:8080/oauth/callback` (follows
`ARTIFACTS_PORT`). Set `OAUTH_CALLBACK_URL` to an absolute URL at that path
if the browser uses a different address. Authorization links expire after
ten minutes. Expired credentials refresh on use if a refresh token was granted.
Disconnect removes local credentials and pending authorization. Editing the URL,
authentication mode or scopes, or deleting the server, also clears them.

The web service encrypts OAuth secrets in Postgres with a generated AES-256 key.
Preserve the `oauth-key` volume alongside the database. A standalone server uses
`OAUTH_KEY_PATH` (default `.oauth.key`). Anyone signed in can add a server.

## Platform accounts

Authentik handles enrollment. To bootstrap the first administrator, set
`PLATFORM_ADMIN_SUBJECT` (Pulumi `artifacts:platformAdminSubject`) to the
verified `sub` for this OIDC client and issuer. Sign in again and confirm
**Users** opens at `/users`, then remove the bootstrap setting. A display
name or email cannot substitute for the subject.

Platform administrators can search accounts, promote or demote users,
suspend or reactivate them, and revoke access. Resource roles and ownership
remain separate. Suspension and revocation clear browser sessions, MCP
grants, pending handoffs, launches, linked OAuth credentials
and device installations with their notifications. They also cancel queued
and running builds and their pending promotions. Private records, ACLs
and ownership remain intact. Revoked users can sign in again immediately;
suspended users must first be reactivated. Reactivation preserves the
previous role and requires fresh sign-in and device pairing.

`GET /api/admin/users` returns `{me,users}` for platform administrators.
POST `{action,revision}` to `/api/admin/users/{id}` from the configuration
origin. Actions are `promote`, `demote`, `suspend`, `reactivate` and `revoke`.
Refresh on HTTP 409: stale revisions and removing the last active admin
are rejected. `account_audit` records the actor, target, action, revision
and time of each successful change.

## Sharing and access

The verified issuer and subject identify an account. A profile name is a
label. Use the account ID for assignments. New artifacts start private.
Viewers launch the promoted app. Editors can also read source, save drafts,
build and preview. Administrators can promote and manage sharing. Only the
owner can delete the artifact or change its origin. Browser users can inspect
the compiled code they receive.

Sharing is the only gate. Anyone who can view an app opens it straight after
sign-in, and it acts with that person's own stores and connected accounts,
within its bindings. There is no per-app approval, so share edit access only
with people you trust to act through your accounts. Public apps show a
dismissible sign-in reminder. If an app uses an MCP account you haven't
connected, it still opens and the shell offers **Connect**.

`GET /access` lists launchable artifacts. Administrators can read
`/access/{artifact|store|connection}/{id}` and PUT `{acl,revision}` with the
current access revision. `acl.members` maps user IDs to roles;
`acl.authenticated` grants a group role. Store data permissions come from
`assignments` and `roles.grants`. A grant selects a collection or object
prefix, operations, an `own`, `shared` or `all` scope and optional update
fields. Configure `roles.collections` before inserting data. The server
stamps `authorField` and applies `visibilityField` and parent rules.
Creator-private records stay private even from store administrators and
owners. See [Comments](examples/comments/stores.json) for parent rules and
[Feedback](examples/feedback/stores.json) for create-only and reviewer roles.
Parent rules apply to records in the same store. A link to an object in
another store grants no access. The object store checks its own prefix,
role and ownership rules independently. For example, a Feedback reviewer
needs a separate grant for snapshots.

Bindings with nonempty constraints can restrict `resources/read` to an exact URI by prefixing the URI
with `=` in `resourcePrefixes`. For grouped tools and event streams, set
`constraints` to an array of JSON strings. Each line in the editor is one
rule, for example:

```json
{"method":"tools/call","name":"execute","arguments":{"action":"light.turn_on","input":{"entity_id":"light.kitchen"}},"numbers":{"/input/brightness_pct":[0,100]}}
```

Once any rule exists, every tool call and event stream must match a rule
by method, name and complete arguments. `numbers` maps JSON pointers under
arguments to inclusive ranges for optional numeric fields. `strings` maps
required top-level argument names to inclusive UTF-8 byte ranges, for example
`"strings":{"summary":[1,256],"expected_revision":[43,43]}`. Keep targets
in `arguments` to restrict the call to an exact device or list. Provider
validation still applies. Empty constraints retain the original binding
behavior.

Each version declares `access.purposes` by binding alias, including
`dep.<import>.<slot>`. Purposes document the request; nothing prompts for them.
For public launch set `acl.public` on the artifact. `access.publicAccess`
lists aliases available anonymously. Only explicitly scoped store actions
that the store also grants to `public` are available. OAuth and management
actions require a signed-in account. On fresh `--composition` examples,
`--public-feedback` enables anonymous launch of the consumer apps and grants
only submission and snapshot creation. The inboxes stay private.

Operators can pin an existing dedicated Force DCR registration when the provider
scopes permissions by client ID. Set `artifacts:oauthPins` in Pulumi to a map
from connection UUID to the unpadded base64url SHA-256 digest of the exact
endpoint, one newline and the public client ID. Disconnect discards tokens and
pending flows but retains that registration for reconnection. Missing or
replaced registrations block use. To rotate, provision the replacement under
the same provider restrictions before switching the app to a newly pinned
connection. A new grant may also need explicit provider approval.

MCP clients discover the authorization server from the `/mcp` challenge.
Use DCR or an external HTTPS CIMD URL, the exact `/mcp` resource, S256 PKCE
and an approved redirect URI. Native clients (`application_type: native`)
can register a portless HTTP loopback IP callback and choose a port at
authorization. The IP, path and query must match. Token exchange requires
the full callback including the chosen port. Other callbacks match exactly.
Scopes are `artifacts:read`, `artifacts:write`, `stores:read`, `stores:write`,
`connections:read`, `connections:write` and `access:manage`.
With `access:manage`, administrators use `get_access` and `update_access`
for the same artifact, store and connection policies as Sharing. Pass the
access revision as `expectedRevision` and the complete edited `acl`.
With `artifacts:read`, use `list_launchable_artifacts`, `list_importable_artifacts`,
`notification_status` and `notification_impact` for the UI lists and warnings.
These tools run only through authenticated MCP.
The agent acts as the approving user within those scopes. Rotate refresh
tokens on every use. Review or revoke grants at `/oauth/grants`.

## Authoring skill over MCP

Clients supporting the [MCP Skills extension](https://modelcontextprotocol.io/extensions/skills/overview)
can discover [authoring-artifacts](.agents/skills/authoring-artifacts/SKILL.md).
Use `skills/list` or `skills/get` with `skill://authoring-artifacts/SKILL.md`,
then `resources/read` for the entry and references named in its manifest.
All authenticated MCP clients can read this static guidance. Tools and app
data still require their own scopes and grants.

To bundle another skill, create `.agents/skills/<name>/SKILL.md`. Match the
folder name in frontmatter, supply a description and set `bundled` under
`metadata` to the string `"true"`. Rebuild the server. The entire opted-in
directory ships, including supporting files. Use only shareable content,
regular files and simple ASCII names (letters, digits, dots, `_` and `-`).
Hidden paths and symlinks inside a bundle fail the build. Keep each skill
within 512 files and 16 MiB. Other skills stay local.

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

Saving a version does not enqueue work. PostgreSQL stores the build request
and its dispatch intent together. JetStream delivers job IDs. Workers renew
leases, retry infrastructure failures up to three attempts, and run one
compiler at a time. Scale with `docker compose up -d --scale builder=2`.
The compiler runs as an unprivileged process with cleared environment, blocked
socket creation, a temporary workspace and fixed shell dependencies. Limits:
128 modules, 2048 files, 64 MiB each for source and output, 2 MiB compiler logs,
60 CPU seconds and 120 seconds wall time per attempt.

The digest covers the shell sources and lockfile, builder script, Dockerfile
with pinned Node image, entry, sorted source hashes, root configuration and resolved import graph.
Successful outputs are shared across versions of the same artifact via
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

## Run a custom MCP server

Use [the word counter](examples/headless) for a server without a UI. Choose
`mcp-v1` and set the entry to `artifact.json`. To add a server to a Solid or
Svelte app, keep the browser entry and add the manifest alongside it. See
[Todo](examples/todo/artifact.json) for store operations, a prompt, an event
and a skill. A manifest reserves `server/`, `skills/` and `artifact.json` for
the server. These files stay out of the browser bundle. People with source
access can still read them. Keep secrets out of the package.

Each handler is a standalone ES module exporting an async default function
`(ctx, input)`. A fresh [JavaScript worker](runtime/README.md) runs it in
WebAssembly. Declare every handler and store in the manifest. Store operations
require an `artifacts` binding with the corresponding tools and store URI
prefix, and caller access. Production keeps guest calls to
remote servers disabled. Set up reminders from the app through `shell:intents`.

Build and promote the exact version. Use a `self` binding for the app's own
server. A binding to `endpoint:<artifact UUID>` in another app can call pure
handlers; it cannot use the target's delegated store or event rights. A
preview cannot borrow the promoted app's `self` access. Before switching
versions, reconcile open writes. An unknown outcome requires a read before
any retry.

External access requires `"external": true`, an owner build, promotion and
artifact view access. Connect to `/mcp/<artifact UUID>` on the configuration
origin with OAuth. Request `endpoint:read` for discovery, reads and event
streams and `endpoint:call` for tools. The token audience is the exact endpoint. The
platform `/mcp` remains a separate audience. Replacing the active build ends
access to the previous event stream.

Events belong to one build, user and event name. Declare an optional object
`schema` for the payload. `ctx.events.emit(name, data)` returns `{id}`.
Replay covers up to 1,024 entries and seven days. Refresh the snapshot after a
gap. For store-backed servers, replay and live event delivery require current
administrative access to every declared store. These events carry only a
refresh signal: the host discards the supplied data before persistence.
Read the current resource to enforce record permissions. Each replica allows
8 streams per user, 24 per artifact and 64 total. Store writes and event
emission commit separately.

### Deployment and recovery

Compose enables endpoints with a loopback sidecar on both web and builder.
Pulumi uses `artifacts:enableEndpoints` (default false). Deploy both sidecars
and migrations before publishing a server. Check `runtime-ready` in each
sidecar, build the word counter and verify denied access before enabling a
store-backed app. The sidecar has no application volume or credentials.
It allows eight concurrent workers, five seconds per invocation and 32 host
calls. Guest store snapshots and ACLs are capped at 1 MiB; host replies must fit
the 256 KiB transport budget.

To stop new invocations, set the flag to false and replace both deployments.
Apps that depend on `self` need their previous UI-only promotion to work
without the runtime. Preserve stores, receipts and grants for investigation.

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

### Show the last data first

Call `keep(value)` from `shell:bridge` after each load with plain JSON data of
up to about 1 MB. The next open gets it from `await kept()` before any request
finishes, or `undefined`. The host page stores it in this browser for the same
build and browser session. Mark it as old until live data arrives, and never
act on it.

### Agent sessions

A person can link one of their agent sessions to an artifact they can edit.
What they send from the page then reaches that session, and the session can
show them a page. The newest session wins. With nothing linked, messages wait
for the next session.

The agent calls `link_session` on `/mcp`, subscribes to the `session.message`
event for its session, and replies with `answer_message`. `show_page` moves the
person's open pages to a route, except a page with unsaved edits.
`list_session_links` and `unlink_session` complete the set. Artifact code cannot
call these tools. See [the agent steps](.agents/skills/authoring-artifacts/references/sessions.md).

Apps use `session` from `shell:session`. `current()` and `subscribe(listener)`
give `null` where messages cannot be sent, such as in a launch, for visitors
and for people without edit rights. Otherwise they give `{ link, messages }`,
where `link` is `null` or `{ label, since, listening }`. The app never sees the
session ID. `send({ text, about })` works only right after a click or key press.
`text` holds up to 4,000 characters and `about` up to 500.

### GLB viewer

Both shells expose `mountGlbViewer(element)` from `shell:geometry`. Give the
element a height before you mount. Pass a `Uint8Array` with self-contained
GLB v2 bytes to `await viewer.setGlb(bytes, { signal })`. The viewer accepts
up to 64 MiB. Drag to orbit, right-drag to pan, and scroll or pinch to zoom.
Call `viewer.fit()` to reset the camera, `viewer.setGlb(null)` to clear the
mesh, and `viewer.dispose()` on teardown.

For MCP geometry, read the resource through `shell:bridge`, check
`model/gltf-binary`, and decode its base64 `blob` before you pass it to the
viewer. The viewer does not fetch model URLs.

For part-by-part views, `readParts(bytes)` returns the named parts of a GLB in
millimetres, and `createScene(element)` draws them with cuts, pull-apart and
picking. See [the shell recipes](.agents/skills/authoring-artifacts/references/shells.md#show-a-model-part-by-part).

### PDF viewer

Both shells export `mountPdfViewer` from `shell:pdf`. Pass a visible host
element and a `Uint8Array` of PDF bytes. The viewer renders pages as you
scroll and supports selection and search when the PDF includes text.
See [the shell recipes](.agents/skills/authoring-artifacts/references/shells.md#show-a-pdf)
for zoom, search and cleanup.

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
handlers. Browser sessions and agent bearer tokens resolve the caller on the
server. A request cannot select another user's credentials.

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
the active version's MCP bindings, limited by the visitor's rights.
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
3. Open **Done tasks and settings**, turn on **Tell me about new tasks** and
   grant notification permission.
   Close the app and create a task from another launch or the store editor.
   The notification links to the new task. Turn the preference off in Todo,
   disconnect that device, or reset browser sessions in artifact settings.

In **Settings → Appearance**, set a page title, theme color, background and
icon independently of installation. Each version stores these in `appearance`
(`pageTitle`, `themeColor`, `backgroundColor`, `icon`). Defaults are the
artifact title, `#162235`, white and an icon generated from the artifact ID. Changes to `document.title`
update the browser tab. Add an SVG, PNG or WebP under `assets/` and enter its
path to generate the favicon, Apple touch icon, install and notification icons.
Use rasters up to 2048 × 2048 (4 MiB) or simple SVG paths (256 KiB).
Convert text to paths and avoid filters, masks, patterns and embedded images.
Missing or unreadable files fall back to the generated icon.

Promoted browser apps on their own origin default to standalone installation,
including public apps. Headless servers and previews have no install page.
Under **Progressive web app**, customize the name and display mode or turn
installation or notifications off, then save and promote. Notifications and
reminders are on by default for signed-in people. The browser's own permission
prompt is the only question they see.
While open, the shell checks for promotions
every minute and on resume or reconnect. It downloads the new build into
the browser cache, then opens it by itself at the same route once the page is
hidden or unused for 30 seconds. It waits while text is typed in, a call is
running or `navigation.setDirty(true)` holds the page.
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

## Personal reminders

An app creates a timer or reminder in one call, without a review step. It
reaches every device where that person has allowed notifications for the app,
including devices they allow later. `disableDelivery` mutes one device. Use
generic lock-screen text and a local route that can handle completed or
deleted tasks.

`sent` means the push provider accepted a message. `claimed` means the service
worker retrieved it. Neither confirms that the user saw a notification.
Inspect reminders after changes to app permissions or a gap in store history.

## Store events and Web Push

Compatible notification rules keep running across promotions. An unavailable
target, lost access or a disconnected account can pause a rule. Configuration
lists the reason. An enrolled browser receives a separate platform notice that
opens the app.

PostgreSQL records committed changes for 30 days, including changes from the
editor, RPCs and MCP. `events/list` describes `record.created`, `record.updated`,
`record.deleted`, the equivalent `object.*` events and `schema.updated`.
Events carry `id`, `timestamp`, `name`, `storeId`, `before`, `after`,
`changedFields` and, where applicable, `collection` and `recordId` or `key`.
Object events contain metadata, not file contents.

On `/mcp` each notification also carries the standard MCP fields `eventId`,
`name`, `timestamp` and `data` beside `event`, and the server advertises the
`io.modelcontextprotocol/events` extension. Agent clients can subscribe there.
`session.message` exists only on `/mcp`.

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
      title: 'New task', body: '{{after.title}}',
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

Remote streams may send either the legacy `params.event` object or a standard
MCP event with `eventId`, `name`, `timestamp`, `data` and `cursor`. For standard
events, templates use `{{id}}` for the event ID and `{{data.field}}` for object
payload fields. Each installation and rule deduplicates replayed event IDs while
the corresponding delivery records are retained.

Set `VAPID_SUBJECT` to an operator `mailto:` or HTTPS contact and preserve
the `oauth-key` volume, which holds `.vapid.key` alongside the OAuth key.
The web process encrypts Web Push messages for Google, Mozilla, Apple or
Windows push services. The sender retries transient failures up to five total
attempts. Delivery IDs are retained for 30 days; interrupted sends can repeat.
Expired endpoints require a fresh opt-in. Browser and OS policies determine
when notifications appear.

## Production

Pushes to `main` and incoming runs use [Tekton](.tekton/artifacts.yaml)
to build amd64 and arm64 images for the web server, isolated builder and
CloudNativePG 18 with Barman and the legacy PGMQ extension. The pipeline publishes indexes and reports
their full digest references as compact JSON in `published-images` under `image`, `workerImage` and `postgresImage`.
Homelab handles Pulumi for `artifacts/prod` after successful pushes to the current `main` revision.
Incoming runs only publish images.
There is no preview stack or test stage. Run checks locally before pushing.
See [database recovery and JetStream operations](infra/rollout.md).
Run `bash infra/check-restore.sh` to test a
base backup and point-in-time recovery against disposable local Garage storage.

The [Homelab Pulumi program](https://git.holdenitdown.net/rfhold/homelab/src/branch/main/programs/artifacts) uses the Pantheon `ingress/default-gateway`.
Point both DNS names at that gateway and attach certificates covering:

- `artifacts.holdenitdown.net`: configuration, gRPC-Web, `/mcp` and OAuth callback.
- `*.artifacts.holdenitdown.net`: runtime origins and installed apps. Register
  a single-label HTTPS origin such as `https://todo.artifacts.holdenitdown.net`.

Set Pulumi `artifacts:authentikBaseUrl` and `artifacts:slug`. Before an
upgrade, verify backups and rehearse restores of PostgreSQL, Garage and keys.
Map the verified historical owner explicitly with `artifacts:legacySubject`
(`ARTIFACTS_LEGACY_SUBJECT`) before first login. Without this mapping,
legacy resources remain unclaimed. Review public access per origin, replace
legacy versions with purpose declarations, and reauthorize old clients and
devices. Rehearse Comments conversion on copies and reconcile every message
before switching stores. Historical display names do not prove authorship.
If cutover fails, keep ingress closed while restoring the matching backups.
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
