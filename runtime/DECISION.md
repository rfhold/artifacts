# JavaScript engine decision for fixtures

Use QuickJS-NG 0.18.0 via `rquickjs` 0.15.0 in Wasmtime 52.0.1 for the fixture worker. Keep custom endpoints disabled for untrusted code until independent review. The [wire contract and limits](README.md) apply to this decision.

## Candidates

Javy 8.1.0 declares WASI targets and depends on `rquickjs` 0.12. The direct QuickJS-NG build supports `wasm32-unknown-unknown` without a WASI adapter. That keeps the allowed import list small. We reviewed Javy's build requirements and ran the QuickJS-NG experiment directly.

Boa 0.22.0 uses Rust throughout. The comparison feature gives Boa a fixed clock, a deterministic test seed and an idle module loader. Both candidates use the same SDK, process protocol and Wasmtime limits. QuickJS also limits its own heap. Both handle async functions, sequential host effects and top-level `await`.

Boa rejects `export default async () => 42`. It accepts `export default (async () => 42)` and `export default async function() { return 42 }`. The tests preserve that distinction. Use the default QuickJS build for integration.

The Component Model could generate host and guest bindings from WIT for fixed store records and typed errors. The broker still needs JSON for arbitrary tool arguments, event data and results. This experiment uses core WASM imports and explicit range checks. Revisit WIT before independent guest releases or host resource handles. The experiment lacks a Component Model performance comparison.

## Reproduction

Use a fresh process per request. Run these commands from `runtime/`:

```sh
cargo test --locked --release -j2 --features compare-boa
python3 bench.py target/release/artifacts-runtime
cargo test --locked --release -j2
python3 bench.py target/release/artifacts-runtime
```

The last build restores QuickJS. The `compare-boa` feature replaces the guest for the experiment. Avoid `--all-features` for the worker image.

`bench.py` times process launch through exit. Each row has 100 samples. The first three rows per engine each use one caller. The mixed case uses four concurrent callers and four synthetic tenant labels. Each store or MCP request makes two calls. The broker column measures median Python time to parse both requests and flush both replies. It excludes pipe transit and real downstream service time.

The first process measurement includes OS startup effects. Later processes can reuse OS file caches. No measurement reuses a live instance. Resident memory uses Linux `RUSAGE_CHILDREN` peak RSS and can include the Python parent's footprint at fork. Treat these numbers as local comparisons.

## Local results

The release builds used Linux x86-64, AMD Ryzen AI Max+ 395, Rust 1.98.1, Clang 23.1.5 and Python 3.14.10. Both engines passed 13 process tests, with the syntax difference above.

| Guest | WASM bytes | Precompiled bytes | Worker bytes | First process ms | Peak RSS KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| QuickJS-NG | 813,790 | 3,310,368 | 4,735,832 | 13.13 | 14,492 |
| Boa | 4,953,593 | 17,968,984 | 19,394,456 | 28.03 | 40,280 |

| Guest | Fixture | p50 ms | p95 ms | p99 ms | Requests/s | Broker µs |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| QuickJS-NG | Calculation | 2.35 | 2.77 | 3.19 | 353.4 | 0 |
| QuickJS-NG | Store read and write | 2.49 | 2.87 | 3.02 | 396.4 | 31.0 |
| QuickJS-NG | Two MCP pages | 2.38 | 2.81 | 3.27 | 416.4 | 28.5 |
| QuickJS-NG | Mixed, four callers | 2.38 | 2.79 | 2.92 | 1617.0 | 26.5 |
| Boa | Calculation | 8.91 | 10.29 | 10.80 | 108.1 | 0 |
| Boa | Store read and write | 9.73 | 10.78 | 11.05 | 102.5 | 39.3 |
| Boa | Two MCP pages | 10.01 | 15.72 | 24.82 | 90.3 | 51.9 |
| Boa | Mixed, four callers | 10.30 | 12.11 | 19.92 | 366.9 | 33.8 |

QuickJS-NG had lower p95 latency in every fixture, smaller modules and lower peak memory. A provisional 10 ms p95 budget for local worker overhead leaves room for broker I/O within the five-second cap. The measurements exclude real network, queue and authorization latency.

## Gates and maintenance

The single-process deadline includes all host waits. The fixture tests kill and reap one worker mid-call and verify that a concurrent request succeeds. A separate test checks a five-second broker stall. Each tenant receives a separate process. No pool reuses globals, handles, logs or responses.

The current limits are provisional. Measure representative interactive and background workloads with the real broker before acceptance. Set queue depth, reserved capacity, downstream deadlines and tenant quotas there. Require a sandbox review, per-effect authorization tests and reconciliation for interrupted writes.

For security updates, check the Wasmtime, QuickJS-NG, `rquickjs`, Boa and Rust advisories. Update exact dependency pins and both lockfiles. Rebuild the guest and host together for each deployment architecture. Inspect the WASM imports and repeat both suites and benchmarks. Verify the image with no network, a read-only root and restricted resources.

Stop rollout on isolation failure, an unexpected import, an interruption failure, an unresolved security advisory or a compatibility regression. Disable custom handlers and retain the declarative scheduler. Restore only a reviewed, compatible worker and bundle pair.
