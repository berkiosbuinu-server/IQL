# IDB Replication Readiness — 2.2.0

## Status

This document defines the design boundary for a future replication implementation. **There is no working replication transport in IQL 2.2.0.** No leader election, quorum protocol, cross-node conflict resolution, automatic failover, or replica promotion is provided.

## Durable source of truth

A replica must consume committed, ordered changes from a database-level change stream. It must not copy the internal MVCC index sidecar as if it were a replication log. The `.idb` WAL and its committed revision are the local durability boundary.

## Required replication position

A future protocol should identify a stream with:
- stable database identity
- stream/epoch identifier (changed after restore or lineage reset)
- monotonically increasing committed revision
- schema/protocol version

A replica acknowledgement must include the exact stream identity and applied revision. A revision alone is insufficient because two restored or independently created databases can have the same revision number.

## Required change record

A future change record should carry:
- stream identity and commit revision
- transaction/batch identifier
- ordered operations within the transaction
- logical document ID
- operation kind (`put` or `delete`)
- payload and integrity digest for `put`
- idempotency key

The receiver must apply the complete source transaction atomically or not apply it at all.

## Initial topology

The first supported topology should be **single-writer primary with one or more read replicas**:
- one authoritative primary accepts writes
- replicas apply committed transactions in source order
- replicas expose their applied revision and lag
- promotion is an explicit administrative action after fencing the old primary

Multi-primary writes are out of scope until conflict semantics, transaction ordering and consensus/fencing are implemented.

## Recovery and safety requirements

Before production replication:
1. Define a stable database UUID and lineage epoch.
2. Persist a replication cursor and transaction apply state.
3. Make replay idempotent across disconnects and process restarts.
4. Verify transaction checksums and source ordering.
5. Detect divergent histories and refuse silent overwrite.
6. Define snapshot bootstrap and WAL/change-stream retention.
7. Implement primary fencing to prevent split-brain writes.
8. Test network partitions, duplicate delivery, reordering, partial batches, crash recovery and replica promotion.

## Relationship to MVCC

The MVCC version index is a local query accelerator. It is rebuildable and must not be treated as a globally ordered replication stream. Replica snapshot reads must report the replica's applied revision; clients must not assume that a replica has caught up with the primary unless the required revision has been acknowledged.
