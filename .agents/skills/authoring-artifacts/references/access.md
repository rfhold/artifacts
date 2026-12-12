# Access and reusable libraries

List each audience, its actions and whose data it can see.
For each action, trace the request through these checks:

| Check | What it controls |
| --- | --- |
| Agent MCP scopes | Which tools the agent can use as the user. The user's own rights still apply. |
| Artifact access control list (ACL) | Who can launch, import, edit or administer the artifact. |
| Version bindings | Which MCP operations, tools and destinations the app can request. |
| Browser consent and OAuth | Whether the user approves this app's request and authorizes each external account. |
| Store policy | Which records, fields or objects the actor can access, even through another client. |

A successful owner preview proves little about a visitor's access. Check each audience separately.
Never infer permission to grant access, expose data or promote a version from a request to build an app.

## Choose the audience

New artifacts start private. Use account IDs from the user or an authoritative account record, never profile names.
`acl.members` maps individual IDs to roles. `acl.authenticated` gives a role to all signed-in users.
Both grants count; a weaker individual role cannot restrict a group grant.

- `viewer`: launch the promoted app.
- `importer`: pin the artifact as a dependency without editor access. This role alone does not grant launch access.
- `editor`: view, import, inspect source, save, build and preview.
- `admin`: editor rights plus promotion and ACL management. Only the owner can delete the artifact or change its origin.

`acl.public: true` permits anonymous launch. Give signed-in visitors their own view grant if they also need access.
Browsers can inspect compiled code and public configuration. Keep secrets out of both.

For an authorized ACL change, use authenticated MCP with `access:manage` as an administrator:

1. Call `get_access` with `kind` (`artifact`, `store` or `connection`) and `id`.
2. Edit a copy of the complete `acl`. Preserve unrelated members, group grants, assignments and roles.
3. Call `update_access` with `kind`, `id`, numeric `expectedRevision` from the access response's `revision`, and the complete `acl`.
4. On conflict, read the ACL again. Reconcile the requested change against the new policy.
5. Verify the result with `get_access`. After a store policy change, refresh the store revision too.

Omissions remove grants. The artifact or store content revision cannot substitute for the access revision.
These ACL tools do not exist on the app bridge.

## Public shopping list with signed-in contributors

Anyone can read items. Only signed-in visitors can add items or check them off.
Use a dedicated `items` collection with no private fields. For this example the artifact ACL includes `{"public":true,"authenticated":"viewer"}`.
Replace the synthetic UUID with the actual store ID.

Version fields for `create_artifact` or `update_artifact`:

```json
{
  "bindings": [
    {
      "alias": "items",
      "connectionId": "artifacts",
      "operations": [3],
      "tools": ["find_records"],
      "resourcePrefixes": ["artifacts://stores/00000000-0000-4000-8000-000000000001/collections/items/"]
    },
    {
      "alias": "contribute",
      "connectionId": "artifacts",
      "operations": [3],
      "tools": ["write_batch"],
      "resourcePrefixes": ["artifacts://stores/00000000-0000-4000-8000-000000000001/collections/items/"]
    }
  ],
  "access": {
    "purposes": {
      "items": "Read the shared shopping list.",
      "contribute": "Add items or change their checked status on the shared list."
    },
    "publicAccess": ["items"]
  }
}
```

Store ACL fragment:

```json
{
  "assignments": {
    "public": ["reader"],
    "authenticated": ["reader", "contributor"]
  },
  "roles": {
    "grants": {
      "reader": [
        {"collection": "items", "operations": ["read"], "scope": "shared"}
      ],
      "contributor": [
        {"collection": "items", "operations": ["create"], "scope": "shared"},
        {"collection": "items", "operations": ["update"], "scope": "shared", "fields": ["checked"]}
      ]
    }
  }
}
```

`public` assignments apply to anonymous visitors only. Never set `acl.public: true` on a store or connection.
After `await mcp.ready()`, check `mcp.servers().includes('contribute')` before you offer edits.
An alias does not prove store rights. Handle `isError` and request failures without discarding the list.
Test that anonymous visitors cannot write and ordinary contributors cannot rename or delete items.
`fields` limits changes on update only. Use the collection schema to constrain creates.

## Limit bridge access

Use `artifacts` for the built-in connection or the connection UUID for another MCP server.
Give each binding a unique alias. Call `mcp.server(alias)` from `shell:bridge`.
For every alias, including dependency aliases, supply a nonblank `access.purposes` entry of at most 1024 bytes.
Describe the action, data and destination. On update, `bindings`, `access` and `imports` each replace their entire value when present.

Numeric `operations` select bridge methods:

| IDs | Methods in order |
| --- | --- |
| 1–3 | `server/discover`, `tools/list`, `tools/call` |
| 4–6 | `resources/list`, `resources/templates/list`, `resources/read` |
| 7–9 | `subscriptions/listen`, `events/list`, `events/stream` |
| 10–13 | `prompts/list`, `prompts/get`, `completion/complete`, `ping` |

Empty `operations` grants nothing. Empty or absent `tools` or `resourcePrefixes` removes that filter for ordinary bindings.
For known tools, use `[3]` with explicit names. URI prefixes match literal starts; keep the final slash on collection paths.
For `list_objects`, `read_object` and `put_object`, use `artifacts://stores/{storeId}/` plus store role prefixes for key restrictions.
Resource prefixes do not constrain arbitrary external tool arguments.

`access.publicAccess` lists anonymous aliases. For direct aliases, use only operation 3, explicit store URI prefixes and explicit built-in store tools:
`find_records`, `get_record`, `list_related_records`, `write_batch`, `list_objects`, `read_object`, `put_object`, `move_object`, `delete_object`.
Select only the necessary subset. A dependency alias retains its pin restrictions.

Each user authorizes a shared OAuth connection separately. Keep credentials on the server.
For `CONSENT_REQUIRED`, direct the user to the browser access review.
**Connect** authorizes the account; **Allow** approves the app request. The user can deny it.
A change to purposes, destinations, grants or store mappings can require fresh consent.

## Protect records at the store

Assign role names through `acl.assignments` and define each role in `acl.roles.grants`.
Each grant selects one collection or object key `prefix`, operations and a scope.
`own` requires the signed-in creator. `shared` covers nonprivate items. `all` still respects privacy and parent checks.
Grants add together. A second unrestricted update grant defeats a field limit.

Set `roles.collections` before the first insert. Records retain their original rules.
For example, use these rules for Comments:

```json
{
  "threads": {"artifactField": "artifactId", "authorField": "authorId", "visibilityField": "visibility"},
  "comments": {
    "artifactField": "artifactId",
    "authorField": "authorId",
    "parent": {"collection": "threads", "field": "threadId"}
  }
}
```

The server sets the author from the account and checks view access to the referenced artifact.
Only the creator can change visibility, subject to update rights. Private records exclude even other owners and administrators.
Replies require a readable parent in the same store. A reference to an object grants no rights in its store.

## Compose a library

Use a plain JS or TS module across shells. For framework components, match the consumer's shell.
For a library alone, use an entry such as `src/index.ts`.
For an app with a separate management UI, keep that UI as the entry.
Expose a small client module through `exports`, for example `{".":"src/client.ts","date":"src/date.ts"}`.
`artifact:ui` resolves the `.` export or entry. `artifact:ui/date` needs the `date` export.
Use literal import paths. All code shares the consumer's grants; the library's standalone bindings do not transfer.

1. Check `list_artifacts` for editable libraries and `list_importable_artifacts` for additional pins without source access.
2. Choose an exact positive version number. If you lack source access, verify exports with the author.
3. Copy that version's `requirements` exactly, including array order. Map every slot to one compatible store UUID.
4. For a library without requirements, pin just `artifactId` and `version`.

Example consumer fields for Comments:

```json
{
  "imports": {
    "comments": {
      "artifactId": "00000000-0000-4000-8000-000000000002",
      "version": 3,
      "requirements": {
        "conversations": {"kind": "relational", "collections": ["threads", "comments"], "access": ["read", "create", "update"]}
      },
      "bindings": {"conversations": "00000000-0000-4000-8000-000000000003"}
    }
  },
  "access": {
    "purposes": {"dep.comments.conversations": "Read and post comments on this app and resolve threads."}
  }
}
```

Use ASCII letters, digits, `_` or `-` for import and slot names.
The server creates `dep.<import>.<slot>` automatically. Do not duplicate it in `bindings`.
Relational slots need named collections with a string `artifactId` property. Check other schema fields against the library contract too.
Object slots omit `collections`. Slot access accepts `create`, `read` and `update`.

```js
import { context } from 'shell:context'
import { mcp } from 'shell:bridge'

const { alias, storeId } = context.store('comments', 'conversations')
const result = await mcp.server(alias).callTool({
  name: 'find_records',
  arguments: {
    storeId, collection: 'threads',
    filters: [{ field: 'artifactId', comparison: 1, valueJson: JSON.stringify(context.artifactId) }]
  }
})
```

Use the root consumer ID for every operation. Dependency grants permit only:

- `find_records` with the equality filter above and `write_batch` with puts only.
  Prefix IDs with `<artifactId>:`. Include the same `artifactId` in the object you serialize as `fieldsJson`.
- `read_object` and `put_object` with keys under `<artifactId>/`.

Omit `expectedRevision` for creates. Supply the current revision string for updates.
These grants exclude deletes, unscoped reads and event streams.

## Apply the pattern

- **Comments:** Give authenticated participants read and create rights on both collections. Limit thread updates to `resolved` and `updated`.
  Default new threads to `private`. Use stable resource and anchor IDs. Destroy the attachment when the resource changes.
  Panel filters control presentation only.
- **Feedback:** Keep the inbox private. Use create-only `submissions` (relational `feedback`) and `snapshots` (objects) slots.
  Give reviewers separate read grants in both stores. Limit triage updates to `status` and `notes`.
  For anonymous submissions, both dependency aliases need public access and both stores need public create grants.
  Mark sensitive regions with `data-feedback-private`. Check the URL separately for secrets.
  A failed submission can leave a snapshot behind because the writes are separate.

Library promotion does not advance consumer pins. For upgrades, compare exports, requirements, schema and privacy rules.
Review every mapping again. Save and test a new consumer version within the user's authority.
Check that another consumer's records stay outside the pin. Promote only with explicit authorization.
Avoid cycles. Historical pins can prevent library deletion.
