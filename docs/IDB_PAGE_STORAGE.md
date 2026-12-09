# IDB page snapshot format (1.1.0)

IDB checkpoints now use fixed 4096-byte pages in the snapshot file.

Each page contains:
- `IDPG` magic
- sequential page identifier
- snapshot generation (the applied WAL record revision)
- payload length
- checksum over page identifier, generation, payload length and payload
- payload and zero-filled unused capacity

Page zero additionally contains the applied WAL record count, total serialized
body length and declared page count. Remaining pages continue the serialized
document/index snapshot body. Loading validates page order, generation,
lengths, page count and each page checksum before decoding any records.

The previous `IDS1` variable-length snapshot format remains readable, so
existing stores migrate to paged snapshots on their next checkpoint.

**Scope:** this release introduces a fixed-page snapshot container and
per-page integrity checks. It does not yet implement a mutable page cache,
free-page map, page-level B-Tree, or disk-resident secondary indexes. Those
remain separate engine milestones.
