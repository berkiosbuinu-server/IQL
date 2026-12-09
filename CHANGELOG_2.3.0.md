# IQL 2.3.0

## idb-server
- New read-only operations `document.query`, `document.count`, `document.aggregate` (filters, sort, pagination, group-by aggregates) evaluated on a single MVCC snapshot. See `docs/IDB_QUERY_2.3.0.md`.
- Full scan, no secondary index (documents outside `prefix` are skipped before decoding).
- New module `query_ops.rs` with unit tests, plus a handler test covering tenant isolation, snapshots and error codes.

## Status
- NOT YET COMPILED. Written without a Rust toolchain able to fetch dependencies; syntax checked with rustfmt only. Run `cargo test --workspace --no-fail-fast` and report failures.
