# IDB Buffer Pool Manager (1.5.0)

## Purpose

`BufferPool` is a bounded in-memory cache layered on the fixed-page
`PageManager`. It avoids repeated disk reads for resident pages and delays
writes for dirty pages until eviction or an explicit flush.

## API overview

- `BufferPool::new(manager, capacity)` creates a pool with a positive frame count.
- `fetch_page(page_id)` pins and returns a `FrameHandle`; repeated fetches of a
  resident page are cache hits and increment its pin count.
- `page(handle)` provides read access while the handle is pinned.
- `page_payload_mut(handle)` provides mutable payload bytes and marks the frame dirty; page identity and type remain manager-controlled.
- `unpin_page(handle)` decrements the pin count.
- `flush_page(page_id)` writes one resident dirty page to `PageManager`.
- `flush_all()` writes all dirty frames and synchronizes the underlying manager.
- `stats()` reports capacity, resident/pinned/dirty frames, hits, misses and evictions.

## Replacement policy

When no unused frame exists, the pool selects the least-recently-used frame
whose pin count is zero. A dirty victim is written through `PageManager`
before its frame is reused. If every frame is pinned, `fetch_page` returns
`BufferPoolError::Full` rather than evicting a page in use.

Handles include a frame index, page ID and monotonically assigned token. If a
frame is evicted and reused, an older handle no longer matches the token and
is rejected as stale.

## Durability

Dirty write-back calls `PageManager::write_page`; therefore it uses the
single-page redo WAL protocol described in `IDB_PAGE_MANAGER_WAL.md`. A dirty
page not yet flushed exists only in memory and is not durable. Applications
must call `flush_all` (or otherwise ensure dirty pages are flushed) before
requesting a clean shutdown.

## Scope and limitations

This release is a single-threaded buffer pool. It has no latches, mutex-based
concurrent access, background cleaner, dirty-page scheduling, pin guard with
automatic unpin, or WAL-atomic multi-page transaction manager. The existing
`DiskBTree` does not yet use this pool for node access.
