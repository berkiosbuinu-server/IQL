# Changelog

## 3.3.0
- Durable paged MVCC sidecar auto-recovery/activation, commit delta replay, and post-vacuum checkpoint refresh.


## 3.2.0
- Paged visible-ID scans, lease-safe physical vacuum and WAL/payload compaction attempt; exclusive process writer lease documented.


## 3.1.0
- Optional paged MVCC point reads and WAL-commit delta synchronization; hybrid mode, not disk-only.


## 3.0.0
- Snapshot leases and conservative vacuum planning; physical reclamation remains disabled.


## 2.2.0
- Added a checksummed, rebuildable persistent MVCC version-index sidecar.
- Added automatic recovery from missing, stale, or corrupt index checkpoints.
- Added replication-readiness architecture documentation; replication transport and failover are not implemented.
- Kept history vacuum disabled until active snapshots can be safely tracked and released.

## 2.1.0
- Formalized `.idb` database and `.iql` source-file extensions.
- Added strict database opening and IQL source-file compilation APIs.
- Added ordered in-memory MVCC version indexing.

## 1.7.0
- Added `idb-server`, a bounded multi-session TCP server using IQLP/1.
- Added token-based tenant authentication and tenant-scoped document put/get/delete.
- Added per-tenant database ownership, serialized database access, request admission limits, socket timeouts, and a JSON-configured server binary.
- Documented deployment security requirements and production limitations.

## 1.6.0
- Added tenant-safe document identifiers and bounded in-process admission control.
- Added multi-tenant design notes and production limitations.

## 2.5.0
- Lecture paginée du `DiskBTree`, répertoire clairsemé de feuilles, cache LRU borné et API `try_get`/`try_range`.
- Les écritures reconstruisent encore l'arbre complet ; intégration du répertoire principal et des index actifs reste à faire.


## 2.7.0
- Index MVCC paginé expérimental sur disque (`DiskMvccIndex`), répertoire clairsemé, pages checksumées et recherche par snapshot.
- Le chemin actif `MvccDatabase` reste en mémoire en 2.7.0 ; intégration transactionnelle prévue ensuite.


## 2.8.0
- Cache LRU borné sur `DiskMvccIndex`, avec statistiques d'occupation et de hits/misses.
- Format de checkpoint MVCC paginé v2 marqué par sa révision source ; lecture des fichiers expérimentaux v1 conservée.
- API `MvccDatabase::checkpoint_paged_version_index` et `get_at_paged` pour les lectures historiques sur l'index disque.
- Rejet des snapshots plus récents que le checkpoint paginé.
- L'index `VersionIndex` en RAM reste le chemin ordinaire ; mutations incrémentales et vacuum restent à faire.


## 2.9.0
- Journal delta MVCC append-only, checksumé et rejoué après redémarrage.
- Récupération de la dernière frame incomplète et détection des corruptions complètes.
- Synchronisation explicite depuis le moteur MVCC et compaction du journal.
- Le WAL reste autoritaire ; l'index paginé reste une voie opt-in.
