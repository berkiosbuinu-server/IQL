# IDB Page Manager — redo WAL (1.4.0)

## File layout

For a database file such as `store.idb`, the page manager uses a sidecar
`store.wal`. The main file contains a 4096-byte metadata header followed by
4096-byte page slots. Page IDs are one-based.

A WAL record contains:

1. `IDWL` magic and format version;
2. target page ID;
3. complete 4096-byte page after-image;
4. complete 4096-byte allocation-header after-image;
5. checksum over the record.

The record has a fixed length. The sidecar is intended to contain at most one
outstanding record because the page manager serializes each mutation.

## Mutation protocol

For allocation, page rewrite, and page release:

1. Construct the new page image and new metadata header in memory.
2. Append the complete WAL record and call `sync_all` on the WAL.
3. Write the page after-image to the main file.
4. Write the allocation metadata after-image.
5. Call `sync_all` on the main file.
6. Truncate and synchronize the WAL.

The redo record is therefore durable before either main-file after-image is
applied. If the process stops between steps 2 and 5, opening the page manager
replays the page and header after-images before validating the main file.

## Recovery behavior

- Empty WAL: no recovery is required.
- Complete record with valid magic, version and checksum: validate its page
  and header images, replay both, sync the main file, then clear the WAL.
- Incomplete tail shorter than one full record: discard it. The mutation
  protocol does not touch the main file until the complete record has been
  synchronized.
- Unexpected oversized WAL or a complete record with invalid metadata/checksum:
  return a corruption error and refuse ambiguous replay.

## Guarantee boundary

This is a redo journal for **one page mutation plus its allocation metadata**.
It is not a multi-page transaction manager. It does not provide transaction
isolation, concurrent writer coordination, group commit, savepoints, or WAL
integration for `DiskBTree` node splits/merges. The host must enforce a single
writer. The page manager also does not yet have a buffer pool or page latches.

## Operational note

Back up the main `.idb` file and its matching `.wal` file together while the
database is live. For a consistent offline copy, close the database cleanly
and ensure the WAL is empty.
