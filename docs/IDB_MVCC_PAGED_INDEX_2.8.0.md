# IDB MVCC paged index — 2.8.0

## Purpose

2.8.0 adds a bounded page cache and a revision-stamped checkpoint format to
`DiskMvccIndex`, plus an explicit bridge from `MvccDatabase` to that index.

## API

- `DiskMvccIndex::build_at(path, source_revision, records)` writes a v2 index
  carrying the MVCC source revision.
- `DiskMvccIndex::open_with_cache(path, capacity)` opens it with an LRU cache.
  Capacity is capped at 4096 pages; zero disables caching.
- `cached_pages()` and `cache_stats()` expose cache occupancy and counters.
- `MvccDatabase::checkpoint_paged_version_index(path, cache_capacity)` exports
  the current ordered version metadata to a disk checkpoint and returns an
  opened index handle.
- `MvccDatabase::get_at_paged(snapshot, id, index)` resolves version metadata
  from the paged index and reads the payload from the WAL-backed database.

The index checkpoint records its source revision. Reads are rejected when the
requested snapshot is newer than that checkpoint. Rebuild the checkpoint after
commits before serving newer snapshots.

## Compatibility

The reader accepts the experimental v1 index format, but v1 files have no
source revision and cannot be used with `get_at_paged`; rebuild them with
`checkpoint_paged_version_index`. The regular `get_at`, `scan_at`, transaction,
and commit paths remain backward-compatible.

## Important limitations

This is an explicit migration bridge, not yet the default MVCC index. The
existing `VersionIndex` BTreeMap remains resident in RAM and remains the
authoritative in-process structure for ordinary reads, scans, and commits.
Building a paged checkpoint currently materializes its record list before
writing. The page directory itself is retained in memory, and this release
does not yet add incremental page splits, WAL-coordinated page mutations,
automatic stale-index invalidation, or history vacuum.

The WAL remains authoritative. The paged index is a rebuildable derived
checkpoint. Applications must rebuild it after writes before using it for
snapshots newer than its recorded source revision.
