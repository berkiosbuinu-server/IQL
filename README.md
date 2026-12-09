# IQL

IQL is a Rust-based intent language and native intent-data platform. The workspace contains IQL Core, IQL Natural, IQL Autonomous, IQLP, IDB Core, and the IDB Server.

## Workspace

- `crates/iql-core` — IQL parser/compiler and logical model.
- `crates/iql-natural` — deterministic natural-language semantic adapter.
- `crates/iql-autonomous` — event rules and controlled autonomous planning primitives.
- `crates/iqlp` — IQLP/1 message protocol and bounded stream handling.
- `crates/idb-core` — persistent IDB storage, indexes, recovery, tenant namespaces, and admission primitives.
- `crates/idb-server` — authenticated multi-tenant TCP service over IQLP/1.
- `sdk/` — Python and JavaScript SDK foundations.

## Run the IDB server

```bash
cargo run -p idb-server --bin idb-server -- server.json
```

See `docs/IDB_SERVER_1.8.0.md` for configuration, supported operations, security requirements, and current limitations.

## Validation

Les résultats de compilation/tests historiques de 2.2.2 ne valident pas les versions ultérieures. Pour chaque nouvelle version, exécuter `cargo fmt --all -- --check`, `cargo test --workspace` et les tests de récupération/charge sur la machine cible. Voir `STATUS.md`.


## IQL 2.2.0 — multi-écrivains

Voir `docs/IDB_MULTI_WRITER_2.0.0.md` pour la file bornée de commandes, le séquenceur WAL et les transactions batch.


## IQL 2.2.0 — MVCC

MVCC : snapshots, versions immuables, lectures historiques et transactions optimistes atomiques. Depuis 2.2.0, un index ordonné est checkpointé dans un sidecar récupérable. Voir `docs/IDB_MVCC_2.0.0.md` et `docs/IDB_MVCC_INDEX_2.2.0.md`.


## Native file extensions (IQL 2.1.0)

IDB database files use `.idb` (for example `ecole_db.idb`); IQL source files use `.iql` (for example `rechercher_eleves.iql`). See `docs/IDB_IQL_FILE_EXTENSIONS_2.1.0.md` and `examples/`.

## IQL 2.2.0 — index MVCC persistant

L'index des versions MVCC est maintenant sauvegardé dans un fichier dérivé `.idb.mvcc-index`. Le WAL du fichier `.idb` reste la source de vérité ; un index absent, ancien ou corrompu est reconstruit automatiquement. Voir `docs/IDB_MVCC_INDEX_2.2.0.md`.

## Réplication

La feuille de route et les garanties requises sont décrites dans `docs/IDB_REPLICATION_READINESS_2.2.0.md`. La réplication réseau et le basculement automatique ne sont pas encore implémentés.


## IQL 3.2.0

The paged MVCC index now serves visible-ID enumeration and scan paths when active. `MvccDatabase::vacuum` physically reclaims old version records under active snapshot leases (transactions pin automatically), then attempts WAL/payload compaction. A single process-level writer lease excludes competing database owners; concurrent client submissions inside that owner remain serialized by the writer actor. See `CHANGELOG_3.2.0.md`.

## IQL 3.1.0

The optional paged MVCC index can now be activated for point reads. Successful WAL commits append derived index deltas; reads use the paged index when it covers the requested snapshot and otherwise fall back to the in-memory directory. The in-memory directory remains required for scans/recovery. See `CHANGELOG_3.1.0.md`.

## IQL 3.0.0

IQL 3.0.0 adds RAII snapshot leases and conservative vacuum eligibility planning. Physical history deletion remains disabled until it can be coupled atomically to index and WAL maintenance. See `docs/IDB_MVCC_SNAPSHOT_LEASES_3.0.0.md`.

## IDB 2.4.0 — données sur disque
Les payloads ne sont plus chargés en RAM (WAL + fichier de données `.data.<époque>` + snapshot de métadonnées). Voir `docs/IDB_DISK_PAYLOADS_2.4.0.md`.

## IDB 2.5.0 — lecture paginée des index

Le `DiskBTree` conserve désormais un répertoire clairsemé de pages et un cache LRU borné plutôt que toutes les
paires clé/valeur en RAM. Utiliser `try_get` et `try_range` pour propager les erreurs disque. Les écritures
reconstruisent encore l'index complet et les structures actives `Database`/MVCC restent en mémoire ; voir
`docs/IDB_PAGED_INDEX_2.5.0.md` pour les limites et la prochaine étape.


## IDB 2.6.0 — pagination MVCC

`MvccDatabase::scan_page_at(snapshot, after_id, limit)` permet de lire une base par pages bornées, avec un curseur exclusif et une vue stable. Les API précédentes restent compatibles. Voir `docs/IDB_MVCC_PAGINATION_2.6.0.md`. L'index MVCC reste cependant en RAM : cette version ne prétend pas encore fournir un index MVCC disque ni un vacuum.


## MVCC paginé expérimental (2.9.0)
Le crate `idb-core` expose `DiskMvccIndex`, un index de métadonnées MVCC paginé sur disque. Voir `docs/IDB_MVCC_DISK_INDEX_2.9.0.md`. Cette brique n’est pas encore le chemin actif du `MvccDatabase`.


## IDB 2.9.0 — index MVCC paginé

`DiskMvccIndex` dispose d'un cache LRU borné et d'un checkpoint marqué par sa révision source.
`MvccDatabase::checkpoint_paged_version_index` construit un index disque ; `get_at_paged`
permet les lectures historiques avec ce checkpoint et refuse les snapshots plus récents.
Les chemins MVCC ordinaires utilisent encore le `VersionIndex` en RAM : cette API est une
passerelle explicite, pas encore le remplacement complet du moteur. Voir
`docs/IDB_MVCC_PAGED_INDEX_2.9.0.md`.


## IDB 2.9.0 — journal incrémental MVCC

Le B-tree MVCC paginé peut maintenant être ouvert avec un journal delta
(`<index>.delta`). Les changements d'une révision sont ajoutés dans un frame
checksumé et synchronisé sur disque ; le journal est rejoué à l'ouverture et
peut être compacté avec `DiskMvccIndex::compact`. `MvccDatabase::sync_paged_version_index`
rattrape l'index dérivé depuis les versions connues du moteur. Le WAL demeure
la source de vérité. L'overlay delta reste en RAM jusqu'à la compaction et le
`VersionIndex` standard reste encore en mémoire. Voir
`docs/IDB_MVCC_DELTA_JOURNAL_2.9.0.md`.


## IQL 3.3.0

`MvccDatabase::open` and `open_idb` automatically recover the default `.mvcc-paged` index and its `.delta` journal. Point reads and visible-ID scans use this paged path when it covers the requested snapshot; commits append derived metadata after the authoritative WAL batch. Missing or corrupt sidecars are rebuilt, and vacuum refreshes the sidecar after reclamation. The WAL remains authoritative and the in-memory MVCC directory is still required for startup recovery, writes, conflict handling and fallback: this is not a disk-only engine. See `CHANGELOG_3.3.0.md` and `docs/IDB_MVCC_PAGED_PRIMARY_3.3.0.md`.
