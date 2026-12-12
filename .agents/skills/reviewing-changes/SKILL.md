---
name: reviewing-changes
description: Use with making-changes when reviewing changes to the Artifacts platform repository, including the server, shell SDK, builder, and web configuration UI.
---

# Artifacts review inputs

Read the relevant section of the [platform README](../../../README.md). Use these inputs with `making-changes`.

- Compare MCP discovery, scoped execution and gRPC-Web behavior. Check `src/mcp.rs`, `src/catalog.rs`, `src/access.rs` and `src/bridge.rs` together. Test both allowed and denied callers.
- Check `src/runtime.rs`, `src/consent.rs` and `shells/bridge/` for matching route, grant and frame behavior. Exercise anonymous and signed-in launches when affected.
- Match shell imports to `builder/compile.mjs` and the shell lockfiles. Check store changes against `proto/artifacts/v1/store.proto`, policy tests and forward-only migrations.
- For skill changes, compare the embedded manifest and served bytes with the opted-in tree. Keep local review guidance out of MCP discovery.
- From the repository root, run `cargo fmt --all --check`, `cargo test --locked`, `cargo clippy --locked --all-targets -- -D warnings` for Rust. Use `node --test builder/*.test.mjs web/*.test.mjs examples/comments/*.test.mjs` for JS and `pnpm --dir web check` for the UI.
- State which versions and callers were exercised. Distinguish isolated fixtures from production. Check documentation against the resulting interfaces.
