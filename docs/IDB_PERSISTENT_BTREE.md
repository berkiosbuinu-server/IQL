# IDB persistent B-Tree engine (1.2.0)

## Public API

`idb_core::DiskBTree` provides a disk-backed ordered key/value index:

- `open(path)` opens or creates a B-Tree file
- `insert(key, value)` inserts or replaces an entry
- `insert_many(items)` inserts a batch and writes once
- `get(key)` retrieves an exact key
- `range(lower, upper)` returns an inclusive ordered range
- `remove(key)` deletes an entry
- `remove_many(keys)` deletes a batch and writes once
- `flush()` materializes the current entries into fixed 4096-byte pages

The file has a checksummed header and checksummed page records. Leaf pages store
sorted key/value pairs. Internal pages store maximum-key separators and child
page identifiers. The tree is bulk-built bottom-up: leaf overflow creates
additional leaves, then internal levels are built until one root remains.
Deleting entries and flushing compacts the page tree and naturally collapses
unneeded levels.

`Database::build_persistent_index(path)` exports all current secondary-index
memberships into a persistent B-Tree. Each key is a length-prefixed tuple of
(index name, indexed value, document ID), avoiding delimiter collisions.

## Deliberate first-release limitation

This version uses an in-memory ordered map as the mutation workspace and
rebuilds the fixed-page tree on each single mutation. Batch methods avoid
repeated rebuilds. Opening validates every page and reconstructs the ordered
map from leaf pages; point/range operations then use that map. This is a
persistent paged B-Tree file format and API, but not yet an in-place page
manager with WAL-logged node splits/merges or a buffer pool. Those are future
storage-engine milestones.
