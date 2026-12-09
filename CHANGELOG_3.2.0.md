# IQL 3.2.0

## MVCC reads and scans
- Added `DiskMvccIndex::visible_records`, streaming base pages and merging the journal overlay to produce the visible logical-document directory for a snapshot.
- `MvccDatabase::ids_at` and therefore scan APIs use the active paged index when it covers the requested snapshot; otherwise they retain the in-memory fallback.
- The in-memory version directory remains necessary for WAL recovery, fallback and some write/administrative paths. This release does not claim a disk-only MVCC engine.

## Physical vacuum
- Added `MvccDatabase::vacuum`, which caps the reclamation floor at the oldest active `SnapshotLease`.
- `begin()` and `begin_at()` now acquire an internal snapshot lease automatically; callers can also pin historical read views with `lease_snapshot_at()`.
- Retains the newest version at or below the safe floor for every logical document, including tombstones as visibility anchors.
- Deletes candidate version keys in one WAL batch, updates the in-memory directory, deactivates any active paged sidecar, and attempts a full storage compaction.
- `MvccVacuumReport.storage_compacted` distinguishes successful physical WAL/payload rewrite from a logical delete batch whose compaction attempt failed.
- Callers must hold a `SnapshotLease` for the full lifetime of historical reads they need protected. Plain `Snapshot` values do not pin history.

## Process coordination
- Documented and regression-tested the existing atomic process-level writer lease: a second process cannot open the same database for writing while the first process owns it.
- This is exclusive single-writer-process coordination, not simultaneous multi-process writers, shared read-only opening, automatic stale-lock recovery, or multi-primary consensus. After an unclean process crash, inspect/remove the stale lock as documented.

## Safety boundary
- The active in-process paged index is disabled after vacuum because its immutable base may still contain reclaimed records. Rebuild and reactivate it after vacuum.
- A separately retained external `DiskMvccIndex` handle is not revoked by vacuum; applications must discard/rebuild such handles.
- Rust compilation, unit tests and load tests require a Rust toolchain and are not claimed as passed in this environment.
