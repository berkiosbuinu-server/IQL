# IDB MVCC Version Index — 2.2.0

## Purpose

IDB 2.0 introduced immutable MVCC versions persisted as ordinary WAL-backed IDB records. IDB 2.1 added an ordered in-memory index but rebuilt it on every open. IQL 2.2 adds a persistent, rebuildable index checkpoint.

## Files

For `ecole_db.idb`, the derived index checkpoint is stored beside the database as:

- `ecole_db.idb.mvcc-index`
- temporary write file: `ecole_db.idb.mvcc-index.tmp`

The `.idb` file and its WAL-backed records remain the source of truth. The sidecar is a cache, not a second authoritative database.

## Checkpoint format

The binary checkpoint contains:
- 8-byte format magic (`IQLMVI22`)
- database WAL revision (`u64`, little-endian)
- logical document count (`u64`)
- ordered logical document IDs and their immutable version entries
- FNV-1a 64-bit checksum over all preceding bytes

The reader validates the magic, size limit, checksum, UTF-8 IDs, lengths, duplicate keys and complete consumption of the file.

## Open and recovery behavior

1. Read the current WAL revision.
2. Attempt to load the sidecar.
3. Accept it only if its revision exactly matches the WAL revision and its format/checksum validate.
4. Otherwise scan durable IDB records and rebuild the in-memory index.
5. Write a fresh checkpoint. Failure to write the derived cache does not prevent opening the database.

The WAL is always authoritative. A crash between a WAL commit and a checkpoint can leave an older sidecar; the next open detects the revision mismatch and rebuilds it.

## Update behavior

- A successful MVCC transaction updates the in-memory ordered index only after the atomic WAL batch succeeds.
- The full index is checkpointed automatically every 128 WAL revisions.
- Applications can call `checkpoint_version_index()` to force a checkpoint.
- A failed checkpoint does not turn an already committed WAL transaction into a reported write failure.

## Complexity and limitations

- Reads by logical ID use an ordered in-memory BTreeMap and select the greatest revision not newer than the requested snapshot.
- Checkpoint serialization is O(total indexed versions) and therefore is periodic, not performed on every write.
- A stale sidecar is not incrementally replayed; it is rebuilt from the WAL-backed records.
- The index sidecar is not a replacement for the database WAL or a replication log.
- Automatic vacuum is intentionally disabled. The public `Snapshot` value is currently a revision token without complete lease registration/release semantics. A safe garbage collector must know the oldest active snapshot across every reader before deleting any version.

## Operational guidance

Keep the `.idb` file and its `.mvcc-index` sidecar together for faster clean opens. If the sidecar is lost, IDB rebuilds it. Backups must still include the `.idb` database and its supported snapshot/lock files; the sidecar is optional and regenerable.
