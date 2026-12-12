# Choose and use an Artifacts store

Start with the smallest unit that a user edits, reads, or shares independently.

| Need | Choose | Example |
| --- | --- | --- |
| Content that travels with a specific build | Artifact files or public configuration | UI labels, icons, sample data |
| Temporary state for one view | In-memory state | Search text, an unsaved draft |
| Independent edits, filters, references, or atomic changes across records | A relational store | Tasks, posts, comments, review status |
| Whole files with stable paths, MIME types, and independent revisions | An object store | Markdown documents, images, snapshots |
| Searchable metadata plus large files | Both kinds | A feedback record with a `snapshotKey` and a private HTML object |

Older builds still see current data. Previews can write to live stores. Use an authorized test store for trial writes.

Keep related records in one store for atomic writes. Separate stores when ownership, retention, or administration differs. A store ID grants no access.

## Identify the target

Check `tools/list` for current schemas. Examples assume a connected MCP `client`. Mutate only authorized targets within the requested scope.

```js
async function call(name, args) {
  const result = await client.callTool({ name, arguments: args })
  if (result.isError) throw Error(result.content?.[0]?.text || name)
  return result.structuredContent
}

async function* pages(name, args) {
  let cursor = ''
  do {
    const page = await call(name, { ...args, cursor })
    yield page
    cursor = page.nextCursor
  } while (cursor)
}

const candidates = []
for await (const page of pages('list_stores', { limit: 100 })) {
  candidates.push(...page.stores.filter(s => s.spec.name === 'Discussion'))
}
```

`list_stores` lists stores you administer. Check the app's store ID and grants if a store seems absent. The create examples assume unused names. If a name is taken, check the existing store and confirm the intended ID before proceeding. Never overwrite it or silently create a second store.

Administrators can call `get_store` with `{ id: storeId }`. Check `store.spec` against every consumer's requirements. Reuse a compatible store only for intentional data sharing.

List and query tools accept `limit` from 0 through 1000. Zero or omission selects 100. Pass each opaque `nextCursor` to the same query until it returns an empty string. If a cursor goes stale, restart the query. Deduplicate by key if you combine pages across retries.

## Model a conversation

This example models a new store, not a specific library contract.

- Threads own anchors, visibility, and resolution state. Use stable resource IDs that survive title changes.
- Separate comment records let authors reply concurrently without a shared message array.
- `comments.threadId` points to `threads`. The inverse derives replies without a second ID list.
- Both collections carry `artifactId` for scoped queries. A relationship checks the target ID, not consumer identity.

### Create the schema

Supply a nonblank name and exactly one of `relational` or `objects`. Each `schemaJson` contains a **string** with a Draft 7 JSON Schema for one record's fields. Keep the record key and revision outside that schema.

```js
const text = { type: 'string', minLength: 1 }
function collection(name, properties, indexedFields) {
  return {
    name, indexedFields,
    schemaJson: JSON.stringify({
      type: 'object', properties, required: Object.keys(properties),
      additionalProperties: false
    })
  }
}

const { store: discussion } = await call('create_store', {
  spec: {
    name: 'Discussion',
    relational: {
      collections: [
        collection('threads', {
          artifactId: text, resourceId: text, anchor: text, authorId: text,
          visibility: { type: 'string', enum: ['private', 'shared'] },
          resolved: { type: 'boolean' }
        }, ['artifactId', 'resourceId']),
        collection('comments', {
          artifactId: text, threadId: text, authorId: text, body: text, at: text
        }, ['artifactId', 'threadId', 'at'])
      ],
      relationships: [{
        name: 'thread', fromCollection: 'comments', fromField: 'threadId',
        toCollection: 'threads', cardinality: 2, inverse: 'replies'
      }]
    }
  }
})
const storeId = discussion.id
```

Use unique collection names. Index distinct properties that queries often filter or sort. Queries also accept unindexed properties. Avoid `$async`, `x-reference`, and `x-uniqueTarget`.

| MCP `cardinality` | Relation | Source field type | Sources per target |
| --- | --- | --- | --- |
| 1 | One-to-one | `string` | At most one |
| 2 | Many-to-one | `string` | Many |
| 3 | One-to-many | `array` with `items: {type: "string"}` | At most one |
| 4 | Many-to-many | Same array type | Many |

Store only target IDs. Arrays require distinct IDs. Omit absent references instead of `null`. For links with attributes, use a collection with two many-to-one references.

Each relationship needs a unique name and a unique source collection/field pair. Inverse names must be unique per target collection. Without `inverse`, the server uses `fromCollection.name`, here `comments.thread`. Use single path segments for collection names, record IDs, relationship names, and inverses. Avoid slashes, empty names, `.` or `..`, and outer whitespace.

### Create a thread and its first message

**Prerequisite:** This example requires a signed-in author and collection rules before the first write. The server must stamp `authorId` and check `artifactId` on both collections. Configure thread visibility via `visibility` and the comment parent via `threadId` only with explicit authority. Without these rules, the schema alone provides no privacy. The required `authorId` also fails validation without the server stamp.

Use the actual consumer ID as `artifactId`. Generate record IDs once per user action. Retain those keys until the outcome is clear.

```js
const thread = { collection: 'threads', id: `${artifactId}:${crypto.randomUUID()}` }
const message = { collection: 'comments', id: `${artifactId}:${crypto.randomUUID()}` }
const { written } = await call('write_batch', {
  storeId,
  mutations: [
    { put: { key: thread, fieldsJson: JSON.stringify({
      artifactId, resourceId: 'install-guide', anchor: 'requirements',
      visibility: 'private', resolved: false
    }) } },
    { put: { key: message, fieldsJson: JSON.stringify({
      artifactId, threadId: thread.id, body: 'Which versions work?',
      at: new Date().toISOString()
    }) } }
  ]
})
```

`write_batch` commits all mutations in one store or none. Send at least one mutation. Touch each key once. Each mutation contains exactly one `put` or `delete`. The server checks references against the final state. Targets must exist and the writer needs read access to them. `written` contains one record per put in order. Check the keys, server author, and revisions.

### Query and traverse

```js
const replies = []
for await (const page of pages('find_records', {
  storeId, collection: 'comments',
  filters: [
    { field: 'artifactId', comparison: 1, valueJson: JSON.stringify(artifactId) },
    { field: 'threadId', comparison: 1, valueJson: JSON.stringify(thread.id) }
  ],
  sortField: 'at', descending: false, limit: 50
})) {
  for (const row of page.records) {
    replies.push({ key: row.key, revision: row.revision, fields: JSON.parse(row.fieldsJson) })
  }
}
```

All predicates must match top-level fields. An absent field fails even `!=`. Comparisons use `1` =, `2` !=, `3` <, `4` <=, `5` >, `6` >=. Encode the value once: `JSON.stringify(false)` yields `"false"` while `JSON.stringify("open")` yields `"\"open\""`. Record ID breaks sort ties. Use a consistent UTC timestamp format for lexical order. Use lossless JSON tools for integers beyond JavaScript's safe range.

With direct access to `list_related_records`, choose exactly one direction:

```js
const parentPage = await call('list_related_records', {
  storeId, record: message, relationship: 'thread'
})
const replyPage = await call('list_related_records', {
  storeId, record: thread, inverse: 'replies'
})
```

Both return `records` and `nextCursor`. The inverse sorts by record ID, not timestamp. Check that the first message points back to the correct thread. Results include only readable records.

For an imported store slot, use the consumer's alias and store ID. Keep the `artifactId` equality predicate, ID prefixes, and `artifactId` fields above. Use `find_records` for each collection instead of direct traversal. Join comments by `threadId` within the same `artifactId`. Imported grants exclude deletes.

### Resolve a thread

`put` replaces the entire record. For a direct store call, load the current record before the edit. For a slot, use the record from the scoped query.

```js
const { record } = await call('get_record', { storeId, key: thread })
const fields = JSON.parse(record.fieldsJson)
const saved = await call('write_batch', {
  storeId,
  mutations: [{ put: {
    key: record.key, expectedRevision: record.revision,
    fieldsJson: JSON.stringify({ ...fields, resolved: true })
  } }]
})
```

Keep the revision from the user's original read. MCP returns `isError: true` with “Revision changed. Reload before saving.” on a stale revision. The `call` helper above throws that message. Preserve the draft and reload the current record. Compare it with the original before you merge. If edits conflict, ask the user which value to keep. Never drop `expectedRevision` to force an update. Omission means create only. After a timeout, check the original key before any retry.

## Store whole files

Use slash-separated keys without empty, `.` or `..` segments. A folder is a prefix. Include the final slash to distinguish `guides/` from `guides-old/`. Imported slots require an `artifactId/` prefix and support `read_object` and `put_object` within their grants.

These direct MCP calls use standard base64 for UTF-8 text. The nested `key` contains both the store ID and the full path.

```js
const { store: docs } = await call('create_store', {
  spec: { name: 'Guides', objects: {} }
})
const key = { storeId: docs.id, key: 'guides/start.md' }
const contentType = 'text/markdown; charset=utf-8'
const created = await call('put_object', { key, contentType, data: 'IyBTdGFydAo=' })
const files = await call('list_objects', { storeId: docs.id, prefix: 'guides/' })
const file = await call('read_object', { key, revision: created.object.revision })
const replacement = await call('put_object', {
  key, contentType, data: 'IyBTdGFydCBoZXJlCg==', expectedRevision: file.object.revision
})
```

`files.objects` contains metadata. `file.data` decodes to `# Start` plus a newline. Optional `revision` checks the current object, not historical content. Verify the replacement via its new revision. Each object must fit in one RPC. Allow for base64 expansion and message overhead within the 64 MiB RPC limit. Check client and transport limits too.

For an authorized rename, `move_object` takes `{ key, destination: 'guides/intro.md', expectedRevision: replacement.object.revision }`. The destination must be unused in the same store. Check both paths and any dependent links. A move changes the revision.

Object and record writes have no common transaction. For feedback, upload the snapshot first. Save its exact key on the submission. If the record fails, retain the key for reconciliation. A create-only client can lack read or cleanup rights. Report orphan candidates without exposing private contents.

## Evolve the schema safely

1. Check all consumers, even older versions. `update_store` requires administration and read access to every item. Private data can block an update.
2. Fetch the latest `store` via `get_store`. Edit a copy of the complete `store.spec`. Add optional fields first.
3. Call `update_store` with `{ id: store.id, expectedRevision: store.revision, spec: editedSpec }`. Data writes can change the store revision. The server rejects kind changes and incompatible records or references.
4. Verify old and new reads. With migration authority, backfill in small batches with each record's own revision. Reconcile all pages before you require a field. Preserve original IDs and authorship evidence.
5. For incompatible changes, plan a separate store, a verified copy, and a recovery path before cutover. An artifact rollback does not restore data.

Require explicit deletion authority. A record deletion uses `{ delete: { key: record.key, expectedRevision: record.revision } }` inside `mutations`. Resolve dependent references and parent constraints first or in the same batch. `delete_object` takes `{ key, expectedRevision }` from the current object. Only the owner can delete an empty store with its current store revision. Never empty a store to bypass a schema error.
