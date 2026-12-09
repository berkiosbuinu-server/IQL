# IDB Page Manager — 1.3.0

## File layout

The file starts with one 4096-byte metadata page, followed by fixed-size 4096-byte
page slots. Page identifiers are one-based; page `1` begins immediately after
the metadata page. The metadata records the format version, page size, total
slot count, free-list head and generation. Its header fields are checksummed.

Each page record stores a magic value, format version, page type, page ID,
generation, checksum and up to 4072 bytes of payload. Page type `0` is reserved
for free slots; the first four payload bytes of a free slot store the next free
page ID. Nonzero page types are available to higher-level IDB structures.

## Public Rust API

`idb_core::PageManager` provides:

- `open(path)` — create or reopen a page file and validate metadata/free-list
- `allocate_page(page_type)` — allocate a new slot or reuse a free slot
- `read_page(id)` — validate and return a page and its payload
- `write_page(id, page_type, payload)` — replace an allocated page's content
- `free_page(id)` — put an allocated slot at the head of the free list
- `stats()` — return total, free and allocated slot counts plus generation
- `sync()` — request synchronization of the underlying file

`IDB_PAGE_SIZE`, `Page`, `PageManagerStats` and `PageManagerError` are also
publicly exported from `idb-core`.

## Integrity and limits

Metadata, allocated pages and free-list records use checksums. Reopening checks
the metadata, file length and complete free-list chain, including cycles and
invalid references. Allocated page checksums are checked when those pages are
read or modified, rather than scanning every allocated page on open.

This is a page allocation/storage primitive, not a complete transactional page
engine. Updates to page content and allocation metadata are synchronized, but
there is no write-ahead journal guaranteeing atomic multi-page operations or
recovery after arbitrary power loss. A future release must add WAL records and
recovery before claiming transactional crash safety. There is also no buffer
pool, pin/unpin API, page latching, or background eviction. `DiskBTree` remains
separate and continues to rebuild its page tree from an in-memory ordered map.
