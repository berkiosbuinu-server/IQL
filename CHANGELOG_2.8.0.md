# IQL 2.8.0

- Added bounded LRU page caching to `DiskMvccIndex`.
- Added cache occupancy and hit/miss statistics.
- Added revision-stamped paged-index format v2 while retaining v1 file reading.
- Added `MvccDatabase::checkpoint_paged_version_index` and `get_at_paged` as
  an explicit on-disk MVCC lookup bridge.
- Added validation that prevents reads newer than the paged checkpoint revision.
- Rejected records too large to fit in a single 4 KiB index page.
- Added tests for cache bounds, cache hits, historical reads, and stale snapshot rejection.

## Limitations

The normal MVCC read/write paths still use the in-memory `VersionIndex`.
Paged checkpoint creation currently materializes metadata in memory; writes are
not incrementally applied to pages. No automatic vacuum or snapshot lease
tracking is included. Rust compilation and test execution must be performed in
a Rust toolchain environment.
