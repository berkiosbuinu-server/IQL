# IQL 3.3.0

## Durable paged MVCC read index
- `MvccDatabase::open` and `open_idb` now automatically recover and activate the default paged sidecar (`.mvcc-paged`) with its append-only `.delta` journal.
- Existing valid sidecars are replayed and synchronized against the WAL-recovered MVCC directory; missing, stale, or corrupt sidecars are rebuilt from that directory.
- The paged index is therefore the default point-read and visible-ID/scan path after opening, and successful commits append their metadata to its journal.
- Rebuilding a checkpoint resets the paired delta journal so an old journal cannot be mistaken for the new base.
- Physical vacuum now rebuilds the default paged sidecar against the post-vacuum revision before reactivating it.

## Boundaries
- The WAL remains authoritative. The in-memory MVCC directory is still reconstructed on startup and remains necessary for transaction conflict handling, writes, recovery fallback, and administrative statistics. This is not yet a disk-only MVCC engine and does not remove O(number of versions) startup RAM use.
- Custom sidecars enabled explicitly remain application-managed; the automatic sidecar is the database-derived `.mvcc-paged` file.
- A failed sidecar rebuild does not make the database unavailable: reads fall back to the in-memory directory.
- Rust compilation, unit tests, crash tests, and load tests were not run in this environment because the Rust toolchain is unavailable.
