# IQL 3.1.0

- Added opt-in activation of `DiskMvccIndex` as the preferred MVCC point-read path with `enable_paged_version_index` / `install_paged_version_index`.
- Added automatic delta-journal append after successful WAL commits while the paged index is active.
- Added `sync_active_paged_version_index` for retrying derived-index synchronization after an I/O failure or restart.
- `get_at` uses the paged index when it is active and covers the requested snapshot; otherwise it safely falls back to the in-memory version directory.
- Added a regression test for historical/current point reads, commit tracking and fallback after disabling the paged index.
- WAL remains authoritative. Sidecar append failures do not roll back committed data.
- The in-memory `VersionIndex` remains necessary for recovery, listing/scans and fallback. This is an opt-in hybrid migration, not yet a fully disk-only MVCC engine.
- Physical history reclamation remains disabled; no multi-process paged-index writer coordination is claimed.
- Rust compilation and tests were not run in this environment.
