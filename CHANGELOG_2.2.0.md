# IQL 2.2.0

## IDB / MVCC
- Added a checksummed, rebuildable persistent MVCC version-index sidecar (`.idb.mvcc-index`).
- The index checkpoint stores the database WAL revision and an ordered mapping of logical document IDs to immutable revisions.
- On open, IDB loads the checkpoint only when its revision exactly matches the authoritative WAL revision.
- Missing, stale, truncated, or checksum-invalid checkpoints are rebuilt from WAL-backed immutable version documents.
- Added explicit `checkpoint_version_index()` and periodic checkpoints every 128 committed revisions.
- A checkpoint write failure does not invalidate a successful WAL commit; the cache is disposable and is rebuilt on the next open.
- Added tests for checkpoint persistence, stale checkpoint rebuild, and corruption recovery.

## Replication readiness
- Added architecture documentation defining the replication boundary, positions, idempotency requirements, conflict policy and recovery expectations.
- Replication transport, leader election, cross-node consensus and automatic failover are NOT implemented in this release.

## History retention
- No automatic MVCC vacuum or history deletion is enabled.
- Old versions and tombstones are retained because the current public `Snapshot` API does not yet provide complete active-snapshot lease tracking.
- This is deliberate: deleting versions without tracking all readers could break historical reads.

## Validation
- Rust compilation and workspace tests must be run in an installed Rust toolchain environment.

## 2.2.2 — corrections issues du premier build réel
- `iqlp`, `iql-core` : séquences d'échappement doublées (`\\n`, `\\"`) et comparaison `str == &str` qui empêchaient la compilation.
- `iql-core` : 4 tests du parseur utilisaient `\\n` littéral au lieu d'un saut de ligne.
- `idb-core` WAL : un WAL antérieur au snapshot (arrêt entre l'écriture du snapshot et la rotation du WAL) est maintenant rejoué en ignorant les enregistrements déjà couverts, comme documenté ; un WAL en avance sur le snapshot reste refusé.
- `idb-core` snapshot : le bourrage de fin de page doit être nul (il n'était pas couvert par le checksum, une altération y passait inaperçue).
- `iql-natural` : une interprétation heuristique exige toujours une revue humaine, quel que soit le score de confiance.
