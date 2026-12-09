# IDB MVCC paged index

The paged index can be activated for point reads and visible-ID enumeration. `get_at` and `ids_at` use it when its revision covers the requested snapshot; scan APIs build on `ids_at`. The in-memory version directory remains for recovery, fallback and writes.

`DiskMvccIndex::visible_records` streams base pages one at a time and merges the append-only delta overlay to produce one visible record per logical ID. This avoids routing scans through the in-memory `VersionIndex` while the paged index is active, though the resulting ID list is still materialized by `ids_at`.

Vacuum invalidates the active sidecar because its immutable base can contain deleted version metadata. Rebuild it after vacuum. Independent handles opened outside `MvccDatabase` are not automatically invalidated.
