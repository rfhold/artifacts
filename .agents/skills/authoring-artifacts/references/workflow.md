# From request to verified version

## Find the right snapshot

Use `tools/list` for the connection you intend to use. The names below are MCP tool names, without a host-specific prefix.
An absent tool can mean the current token lacks its scope. A tool result with `isError: true` is a failure even when HTTP succeeded.
Use `structuredContent` for successful results when your client exposes the full MCP response.

1. Call `list_shells` for shell IDs, default entries, bridge versions and starter source. Treat the starter as the minimum compatible component.
2. Call `list_artifacts` for editable apps. Use `list_launchable_artifacts` for launch access and `list_importable_artifacts` for additional import-only libraries. Seeing an app does not confer source access.
3. Call `get_artifact` with `{id}`. `artifact` contains `revision`, `latestVersion`, `promoted` and `originId`. `version` contains the **latest** snapshot, including its file manifest.
4. If `promoted` is null, there is no published version. If it is positive and differs from `latestVersion`, call `get_artifact_version` with `{id, version: promoted}`. Inspect both. An update always inherits from the latest version. Do not silently publish someone else's draft.
5. Read source via MCP `resources/read`. Build the URI from the returned ID, one-based version number and exact manifest path. Encode each segment separately:

```js
function fileUri(id, version, path) {
  const suffix = path.split('/').map(encodeURIComponent).join('/')
  return `artifacts://artifacts/${id}/versions/${version}/files/${suffix}`
}
```

Start with the entry, then follow imports, styles, store calls and route handling. The manifest's `data.sha256` identifies content; it is not the source.
If the host cannot read MCP resources, request resource access or the exact source before replacing existing files.

## Create a small draft

For an app with no persistence requirement, start without a store or bindings.
This `create_artifact` input produces an unpublished Svelte counter. Its value intentionally resets on reload.

```json
{
  "title": "Tally",
  "shell_id": "svelte-v0",
  "entry": "src/App.svelte",
  "files": {
    "src/App.svelte": "<script>let count = $state(0)</script>\n<main><h1>Tally</h1><button onclick={() => count++}>Add one</button><p aria-live=\"polite\">Count: {count}</p></main>"
  },
  "appearance": {
    "pageTitle": "Tally",
    "themeColor": "#135845",
    "backgroundColor": "#ffffff"
  }
}
```

Omit `files` to use the shell starter. For Solid use `solid-v0` and `src/App.tsx`.
When supplying `files`, include the entry and every local import. File values are UTF-8 source strings.
Use an SVG in `assets/` for a text-based icon and set `appearance.icon` to that file path.
Appearance and PWA installation are independent. Keep existing PWA configuration; use the configuration UI for settings absent from the tool schema.

If Tally needs a shared history, decide whether people can undo each other's entries.
Separate entries support audit and per-creator policy. A single total requires revision-aware retries and loses history.
If people need both a running count and offline edits, define conflict behavior before advertising offline support.

## Edit without replacing unrelated work

The tool schemas use different naming conventions. `create_artifact` accepts `shell_id` and `origin_id`.
`update_artifact` accepts `shellId`, `originId` and `expectedRevision`. `promote_artifact` uses `expected_revision`.
Use returned values instead of guessing IDs or incrementing revisions yourself.

```js
// call(name, args) here returns successful structured content or throws.
async function saveStyle(call, id, reviewedRevision, css) {
  const { artifact } = await call('get_artifact', { id })
  if (artifact.revision !== reviewedRevision) throw Error('Review the new draft first')
  return call('update_artifact', {
    id, expectedRevision: reviewedRevision,
    files: { 'src/style.css': css }
  })
}
```

Use that patch only when the entry already imports `src/style.css`. Replace each changed file in full.
Omitted file paths survive. A `null` file value deletes that path. To rename, add the new path, update consumers and remove the old path in the same reviewed patch.
Omit unchanged `config`, `access`, `appearance`, `bindings`, `requirements`, `exports` and `imports`. Supplying one replaces the entire corresponding value.
On a stale revision, reread both the manifest and affected files. Reconcile intent rather than resending a stale body with a fresh number.
On a lost response, inspect `list_artifact_versions` and compare file hashes before retrying.

## Build and verify

Saving yields `{id, revision, version, path}`. It does not start a build.

| Task | Call and evidence |
| --- | --- |
| Compile a draft | `request_build({artifactId: id, version})`. Keep the returned build ID. Use `force` only for a deliberate rebuild. |
| Track a job | `get_build({id: buildId})`. Check terminal status with a bounded wait. If still pending, report the job ID. |
| Diagnose | `get_build_logs({id: buildId, after: 0})`. While `more`, advance `after` to the last `seq`. Check the attempt and stream. |
| Verify UI | Open the correct version in Configuration's Preview. Test narrow screens, a nested link, refresh, cancel, a denied action and a stale write. Use disposable data for writes. |
| Verify origin | `list_origins` shows `id`, `origin`, `artifact_id`. Match the assignment by ID. Changing an origin affects the whole app. Registration does not create DNS or TLS. |
| Check notification impact | `notification_impact({id, version})` before promotion. Explain warnings and which subscriptions require another decision. |
| Promote when requested | Recheck the current revision and target. Call `promote_artifact({id, version, expected_revision: revision})`. Its returned ID identifies a build. |
| Confirm live | Check `get_build`, `list_builds({artifactId: id})` for `activeId` and `pendingId`, then `get_artifact` for `promoted`. Open the assigned origin as the intended visitor. |

Only a successful current promotion switches the active bundle. A newer pending promotion can supersede your job.
If a release fails, inspect the first actionable error and confirm what remains live. A prior version can be promoted again with approval.
Reverting source does not revert store contents, policy edits, schema changes or the origin assignment.

## Diagnose by symptom

| Symptom | First check |
| --- | --- |
| Cannot import a package | Confirm the shell's supported imports. Prefer a local module or pinned artifact export. The compiler cannot install packages from the network. |
| Built successfully but visitors see old UI | Compare draft, active build, promoted version and origin. Check the shell update prompt before rebuilding. |
| App opens but data is empty | Verify the current account, store ID, filters, record visibility and pagination. Do not seed a second store as a workaround. |
| Sign-in or access review appears | Check launch rights, purposes, current user’s MCP connections and changed destinations. Let the user decide. |
| App has a write button but writes fail | Trace the binding alias, tool grant, URI prefix, store assignment, allowed fields and expected record revision. |
