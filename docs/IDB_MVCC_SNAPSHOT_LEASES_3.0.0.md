# IQL MVCC snapshot leases and vacuum

Introduced in 3.0.0, snapshot leases pin a revision until the RAII handle is dropped. 3.2.0 adds physical vacuum.

`begin()` and `begin_at()` automatically pin their transaction snapshots. For manual historical reads, `lease_snapshot()` or `lease_snapshot_at(snapshot)` must be held for the entire read lifetime. A plain `Snapshot` is only a revision token and does not pin history.

`vacuum(requested_floor)` selects `safe_floor = min(requested_floor, oldest_active_snapshot)` when leases exist. For each logical ID it retains the newest version at or below that floor, and deletes only older versions. The delete batch is committed to the WAL first; then the live payload set is rewritten and the WAL is checkpointed/compacted. `MvccVacuumReport.storage_compacted` reports whether the physical rewrite succeeded.

Vacuum deactivates the currently active paged index. Rebuild it after vacuum. Any external `DiskMvccIndex` handles must also be discarded because they cannot be revoked by the database handle.
