# IDB 2.4.0 — payloads on disk, not in RAM

## What changed

Before 2.4.0 every document payload lived in a `BTreeMap` in RAM (and was copied again in the MVCC version
index and in its sidecar file), and the snapshot was capped at 512 MiB. A database could not be larger than
free memory, and could not exceed 512 MiB at all.

Now `Database` keeps a **directory** in RAM and the bytes on disk:

| Where | What |
|---|---|
| WAL (`<db>.idb`) | every commit, as before (durability point = WAL fsync) |
| `<db>.idb.data.<epoch>` | append-only payload file, fed by checkpoints |
| `<db>.idb.snapshot` (`IDM1`) | metadata only: per document `id -> (offset, length, checksum)`, plus secondary indexes |
| RAM | per document a 24-byte reference; secondary indexes; MVCC state per version (`Live` / `Legacy` / `Tombstone`) |

* **Reads** (`get`, `try_get`, `scan`, `for_each`, MVCC `get_at`) read the payload from disk and verify its
  32-bit checksum. A flipped byte is reported as `StoreError::Corrupt`, never returned.
* **`checkpoint()`** copies only the payloads still in the WAL to the end of the data file (cost ~ WAL size,
  not database size), fsyncs, writes the metadata snapshot atomically, then resets the WAL.
* **`compact()`** rewrites the data file with live payloads only (overwritten/deleted payloads are garbage until
  then) into a new epoch file, then switches atomically through the snapshot. Memory stays O(one payload).
* **Crash safety**: bytes appended past the snapshot's committed `data_len` are truncated at open; data files of
  an epoch the snapshot does not name are deleted at open; the WAL still holds everything since the last snapshot.
* **No size cap** from the snapshot any more (it only holds metadata and is streamed).
* **Migration**: a pre-2.4 snapshot (payloads inside) is read once, its payloads are written to
  `<db>.data.1`, and a metadata snapshot replaces it. No manual step.
* Second scalability fix: replacing or deleting a document used to scan **every** index (O(index size) per
  write, 35 s for 40 000 documents with unique index values). A reverse map makes it O(entries of that document):
  11 s for the same load, dominated by the per-commit fsync.

## Streaming API

* `Database::try_get`, `try_scan`, `for_each(|id, payload| ..)`, `entries()` (ids + lengths, no payload read),
  `contains`, `len`, `verify_payloads()`, `compact()`.
* `get` / `scan` keep their signatures but **panic** if a payload cannot be read; use the `try_` forms where a
  damaged disk must not crash the process (the MVCC, server, `iql-core` and `iql-autonomous` code now does).
* `MvccDatabase::ids_at`, `get_at`, `live_document_count`; `scan_at` still exists but loads everything.
* `idb-server`: `document.query`, `document.count`, `document.aggregate` now stream one document at a time.
  `document.query` keeps only ids and sort keys of the *matching* documents, then re-reads the requested page.
  `database.stats` also returns `live_payload_bytes` and `data_file_bytes`.

## Measured (idb-core, Linux, release build, per-write fsync)

| Load | Result |
|---|---|
| 3 000 documents x 512 KiB = 1.46 GiB (3x the old cap) | RSS 6 MiB, reopen 0.00 s, 50 random reads 0.03 s, full verification 1.9 s |
| 40 000 small documents, one unique index value each | RSS 40 MiB (about 1 KiB per indexed document), 0.28 ms per write |

Reproduce: `cargo run --release -p idb-core --example large_store -- 3000 512 500` (add a 4th argument `unique`
for the indexed-documents load).

## What is still in RAM (honest limits)

* **The directory and the secondary indexes are still in memory**: about 1 KiB per document that has an index
  entry, less without. A database is now limited by the number of documents x ~1 KiB, not by payload bytes. A
  disk-resident directory and disk-resident indexes (paged B-tree with the buffer pool already in this repo) is
  the next milestone.
* **MVCC keeps every version's state in RAM** (about the id plus 16 bytes per version) and old versions are never
  collected; version GC needs tracking of active snapshots.
* `MvccDatabase::scan_at`, `Database::scan` and `query` (which materialises the *returned page* only) are the
  remaining places that can load many payloads at once.
* Reads go through the writer actor (`ConcurrentDatabase::get`), so they are serialised with commits.
* One process per database file; no replication.
* Tested on Linux only; the Windows behaviour of the new file handling (read handle on the WAL while it is
  truncated, replacing the snapshot) is covered by the same tests but has not been run on Windows yet.
