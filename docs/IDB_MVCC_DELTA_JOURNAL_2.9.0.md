# IDB MVCC incremental delta journal — 2.9.0

## What changed

`DiskMvccIndex` now supports an append-only delta journal beside the paged base
index (`<index-path>.delta`). The base remains a sorted, checksummed paged
checkpoint; the journal stores committed index changes as revision-framed,
checksummed records.

### API

- `DiskMvccIndex::open_with_journal(path, cache_capacity)` opens the base and
  replays its sidecar journal.
- `append_changes(committed_revision, records)` appends one commit's sorted
  metadata changes and calls `sync_all` before publishing them in the overlay.
- `effective_revision()` returns the latest revision represented by base + log.
- `compact(self)` folds the journal overlay into a new base checkpoint, resets
  the journal and returns a fresh handle. The old handle is consumed so stale
  page offsets cannot be reused.
- `MvccDatabase::sync_paged_version_index(&index)` derives all metadata changes
  since the index's effective revision from the WAL-rebuilt in-memory MVCC
  index and appends them to the journal.

## Recovery and durability

The WAL remains authoritative. Application flow is:
1. Commit document changes to MVCC/WAL.
2. Call `sync_paged_version_index`.
3. If the process stops between those operations, reopen the database and call
   `sync_paged_version_index` to catch the derived index up.
4. If a final journal frame is torn, opening truncates the incomplete tail to
   the last fully checksummed frame.
5. A complete frame with an invalid checksum is reported as corruption.
6. Compact periodically to bound the journal replay and in-memory delta overlay.

A base checkpoint that is newer than its journal is safe after a crash during
compaction: the older journal is reset because the new base already subsumes
its committed revision. A journal newer than its base is rejected.

## Important limitations

- This is a single-writer append journal; coordinate updates through the
  database's serialized writer actor. No cross-process journal lock or
  multi-primary coordination is provided.
- The delta overlay is replayed into memory and therefore grows until compaction.
  Compact regularly to keep this bounded.
- Base index creation and compaction still materialize index records in memory.
- The regular MVCC read/write paths still use the existing in-memory
  `VersionIndex`; the paged index + journal is an opt-in lookup path, not yet
  the default replacement.
- The WAL and derived index journal are not one atomic file transaction. This
  is intentional: the WAL commit is authoritative and the index can be caught
  up/rebuilt after a crash.
- Safe MVCC history vacuum and active snapshot lease tracking are not included.
