# IDB roadmap

## Delivered in 1.6.0 — multi-tenant and admission foundations

- Validated tenant IDs and versioned tenant-scoped document keys.
- Cross-tenant key resolution rejection.
- Thread-safe global/per-tenant in-process admission limits with RAII release.

## Delivered in 1.7.0 — first authenticated server milestone

- Bounded TCP sessions speaking IQLP/1, with one thread per accepted connection.
- Per-request bearer-token authentication mapped to server-owned tenant identities.
- Tenant-scoped document put/get/delete and database statistics operations.
- One database handle and writer lease per tenant, with serialized per-tenant access.
- JSON deployment manifest, socket timeouts, and TLS/private-network deployment guidance.

## Next production milestones

1. Make tenant scoping unavoidable in every Database operation and add server-side roles/permissions.
2. Add TLS or a formally supported TLS proxy deployment, hashed/rotatable credentials, graceful shutdown, request deadlines, and observability.
3. Replace per-tenant global mutex serialization with a documented reader/writer concurrency model and transactional WAL covering data, indexes, and metadata.
4. Add multi-process coordination or a sharding/partitioning model; never share a current single-writer database file between server processes.
5. Integrate the B-Tree with page storage and buffer pool without rebuilding the full tree per mutation.
6. Add pagination, query/resource limits, per-tenant quotas, compaction, backup/restore, migrations, metrics, and audit logs.
7. Run repeatable benchmarks and load/soak/crash-recovery tests for target concurrency and dataset sizes on declared hardware.

No release should be described as production-certified until those tests pass and operational procedures are validated.
