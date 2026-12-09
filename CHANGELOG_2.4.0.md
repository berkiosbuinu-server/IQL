# IQL / IDB 2.4.0

## idb-core
- Payloads are no longer held in RAM: WAL + append-only data file (`<db>.data.<epoch>`), 24-byte reference per
  document in memory, checksum verified on every read.
- New metadata snapshot format `IDM1` (streamed, checksummed, no 512 MiB cap). Old snapshots migrate automatically.
- `checkpoint()` is incremental (copies WAL payloads only); new `compact()` reclaims garbage.
- New API: `try_get`, `try_scan`, `for_each`, `entries`, `contains`, `len`, `verify_payloads`, `compact`;
  `StoreStats` gains `live_payload_bytes` and `data_file_bytes`.
- MVCC version index and its sidecar (`IQLMVI24`) store version state, not payload copies; new `ids_at`,
  `live_document_count`; `get_at` reads the payload from disk.
- Fix: writes were O(total index size); now O(entries of the document).
- Removed the unused `parse_version` and `WriterLock::acquire` (the two compiler warnings).
- Tests: 9 integration tests in `tests/disk_payload_tests.rs` (checkpoint/compaction/corruption/leftovers/
  directory mode/RSS), metadata-format tests, legacy-migration test, MVCC history/rebuild test.
- Example `large_store` (load test).

## idb-server
- `document.query` / `document.count` / `document.aggregate` stream the snapshot document by document
  (`QueryCollector`, `Aggregator` in `query_ops.rs`); `database.stats` adds `live_payload_bytes`, `data_file_bytes`
  and counts live documents without reading any payload.

## iql-core, iql-autonomous
- Read paths use `try_get(..)?` instead of the panicking `get`.

## Status
- idb-core: 76 tests pass on Linux (40 unit + 9 disk-payload + 27 existing).
- idb-server, iql-core, iql-autonomous: edited but NOT compiled here (no network for serde). Run
  `cargo test --workspace --no-fail-fast` and report failures.
