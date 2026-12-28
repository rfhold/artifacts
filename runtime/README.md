# Artifacts JavaScript worker

`artifacts-runtime` runs one JavaScript module per process in a fresh Wasmtime instance. Use synthetic fixtures until an independent security review clears the broker and worker.

## Build and run

From `runtime/`, install Rust 1.98 or later, Clang with wasm32 support, and LLVM tools. Both Cargo projects have lockfiles.

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked --release -j2
printf '%s\n' '{"source":"export default async (ctx, input) => input.x * 2","input":{"x":21}}' | target/release/artifacts-runtime
```

The process prints `{"result":42}` and exits. The Docker build uses `runtime/` as its context:

```sh
docker build -t artifacts-runtime:fixture .
docker run --rm -i --network none --read-only --cap-drop ALL \
  --security-opt no-new-privileges --memory 128m --cpus 1 --pids-limit 16 \
  artifacts-runtime:fixture
```

Supply one request on stdin. The image runs as UID and GID 65532. Provide no credentials, mounts, inherited descriptors beyond stdio, or service account token.

## Wire contract

Use dedicated pipes and UTF-8 JSON. Each frame occupies one line with a final LF. Flush each line. The parent drains stdout throughout the invocation.

1. Parent → worker: `{"source":string,"input":JSON}`. Supply a self-contained JavaScript ES module with `export default async function(ctx, input) { … }`.
2. Worker → parent, zero or more times: `{"call":string,"args":array}`. The worker permits only the calls below.
3. Parent → worker, exactly once per call: `{"result":JSON}` or `{"error":string}`. Use `null` for successful operations without a value.
4. Worker → parent, once: `{"result":JSON}` or `{"error":string}`. The process then exits. Discard all pipes and reap the child.

For build validation, send `{"source":string,"validate":true}` without `input`. The worker loads the module and checks for a callable default export. It runs top-level code in the same sandbox, skips the handler and forbids broker calls. It returns `{"result":true}` on success or `{"error":string}` on failure. Validation cannot prove handler behavior or resolve dynamic imports inside a handler.

| JavaScript method | `call` | `args` |
| --- | --- | --- |
| `ctx.store(alias).get(id)` | `store.get` | `[alias,id]` |
| `ctx.store(alias).find(filter)` | `store.find` | `[alias,filter]` |
| `ctx.store(alias).listObjects({cursor})` | `store.listObjects` | `[alias,{cursor}]` |
| `ctx.store(alias).readObject({key})` | `store.readObject` | `[alias,{key}]` |
| `ctx.store(alias).create(record)` | `store.create` | `[alias,record]` |
| `ctx.store(alias).update(record)` | `store.update` | `[alias,record]` |
| `ctx.store(alias).delete(record)` | `store.delete` | `[alias,record]` |
| `ctx.events.emit(name,data)` | `events.emit` | `[name,data]` |
| `ctx.mcp(alias).callTool(params)` | `mcp.callTool` | `[alias,params]` |
| `ctx.intents.create(def)` | `intents.create` | `[def]` |

Use nonempty strings of at most 256 UTF-8 bytes for aliases, IDs, event names and `params.name`. Pass objects for `filter`, `record`, `params` and `def`. Event data accepts any JSON value.

For the first page, call `listObjects({})`. Pass the broker's cursor unchanged for the next page. `readObject` requires a nonempty string key. The broker checks permissions and key prefixes and returns JSON.

Each method returns a promise. The worker serializes broker exchanges, even under `Promise.all`. Await every effect. The worker discards unfinished jobs after the handler settles. A broker error rejects the promise with `Error(message)`. Send only messages safe for the guest. The worker suppresses uncaught exceptions and stack traces.

Example transcript (`>` marks stdin and `<` marks stdout; omit the markers):

```text
> {"source":"export default async (ctx,id) => (await ctx.store('tasks').get(id)).title","input":"a"}
< {"call":"store.get","args":["tasks","a"]}
> {"result":{"title":"Example"}}
< {"result":"Example"}
```

The parent treats any terminal `error`, absent terminal frame, malformed protocol, or unsuccessful exit as failure. A terminal error still permits exit status zero. Cancellation requires the parent to kill and reap the worker and cancel downstream I/O. After interruption, reconcile any outstanding write before a retry. The worker never retries.

## Boundary and budgets

`build.rs` compiles the guest for `wasm32-unknown-unknown`. Cranelift precompiles that WASM for the worker target. Wasmtime loads only the module inside the executable. The worker accepts source text only. QuickJS parses it as a separate module. The worker provides two imports for request data and brokerage, plus a constant zero clock. It provides no WASI imports.

| Per invocation | Limit |
| --- | --- |
| Wall time from process startup, inclusive of stdin and broker waits | 5 seconds |
| Guest execution | 250 million Wasmtime fuel units |
| Linear memory / QuickJS heap | 32 MiB / 12 MiB |
| Wasmtime stack / QuickJS stack setting | 512 KiB / 256 KiB |
| Instances / memories / tables / table elements | 1 / 1 / 1 / 32,768 |
| Initial line / decoded source | 1 MiB / 512 KiB |
| JSON input, call, broker reply or handler result | 256 KiB each |
| Broker calls / simultaneous calls / guest log bytes | 32 / 1 / 0 |

Byte limits exclude LF. The worker counts serialized JSON for inputs and results. Allow room for the `result` envelope on stdout. Fuel or memory can exhaust before a byte limit. The parent must set a separate process deadline for a blocked stdout pipe or host failure.

Return JSON values only. The SDK rejects cycles, `BigInt`, nonfinite numbers and `undefined` under ordinary JSON serialization. JavaScript numbers use double precision. Represent large identifiers as strings. No external module resolver, Node APIs, browser APIs, timers, console, filesystem, sockets, environment or process APIs exist. `Date.now()` returns zero. Never rely on `Math.random()` for secrets or uniqueness.

Treat every guest argument as untrusted. The Rust worker checks call names and basic shapes. The broker must verify bundle digest, SDK compatibility, version, caller, grants, alias and current target policy before each effect. It owns request and response schemas, MIME checks, recursion limits, per-tenant quotas, deadlines, backpressure, audit and cancellation. Keep code, secrets, records and raw responses out of logs.

## Checks

```sh
cargo test --locked -j2
cargo clippy --locked -j2 --all-targets -- -D warnings
cargo clippy --manifest-path guest/Cargo.toml --locked -j2 --target wasm32-unknown-unknown --release -- -D warnings
python3 bench.py target/release/artifacts-runtime
```

See [the runtime decision](DECISION.md) for the alternate engine, experiment, patch procedure and release gates.
