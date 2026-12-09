# IQL — état du projet : 3.4.0 (parité Python — non compilée)

## Base et état 3.0.0
Cette version prolonge IQL 2.9.0. Elle ajoute le suivi RAII des snapshots actifs et un planificateur conservateur des versions candidates au vacuum. La suppression physique reste désactivée : le WAL, l'index et la rétention des données ne sont pas encore coordonnés dans une opération atomique de reclamation.

## 2.5.0 — implémenté dans le code source
- `DiskBTree::open` valide les pages sans reconstruire une map clé/valeur complète.
- Un répertoire clairsemé des feuilles est conservé en mémoire.
- `try_get` et `try_range` lisent les feuilles nécessaires depuis le disque.
- Cache LRU borné à 64 pages ; `cached_pages()` expose son occupation.
- `for_each_range` permet un parcours de plage sans conserver tous les résultats ; `leaf_pages_in_directory` expose la taille du répertoire clairsemé.
- `Database::find_in_persistent_index` permet de consulter l’index secondaire exporté sans charger toutes ses paires.
- Les API historiques `get` et `range` sont conservées comme wrappers de compatibilité ; les nouvelles API
  `try_*` sont préférables pour ne pas masquer les erreurs d'E/S.
- Tests ajoutés pour 20 000 clés, cache borné et corruption de page au moment de la lecture.

## Limites toujours présentes
- Les opérations d'écriture du B-tree reconstruisent encore une génération entière et matérialisent temporairement
  toutes les entrées.
- `Database.documents`, `Database.indexes`, `Database.memberships` et `MvccDatabase.version_index` sont toujours
  des structures en RAM. L'index B-tree exporté par `build_persistent_index` n'est pas encore le répertoire actif.
- Le `BufferPool`/`PageManager` n'est pas encore intégré au format `IDBT` du B-tree.
- Les états MVCC restent en RAM et les anciennes versions ne sont jamais purgées.
- Pas de vacuum MVCC sûr tant que les snapshots/lecteurs actifs ne sont pas suivis.

## Validation
- L'environnement de livraison ne dispose pas de `cargo`, `rustc` ou `rustfmt` : aucune compilation ni exécution
  des tests Rust 2.5.0 n'est revendiquée.
- La validation du ZIP, des fichiers TOML/JSON et la revue statique ne remplacent pas `cargo test --workspace`.
- Les mesures de charge citées dans `docs/IDB_DISK_PAYLOADS_2.4.0.md` sont celles rapportées pour la version
  2.4.0 fournie, pas des mesures de la 2.5.0.

## Prochaine étape technique
1. Écritures B-tree locales avec split/merge et WAL multi-pages.
2. Brancher le B-tree sur le répertoire actif et les index secondaires avec cohérence transactionnelle.
3. Paginer l'index MVCC et ajouter le suivi des snapshots avant tout vacuum.
4. Unifier/intégrer le `BufferPool` au format d'index utilisé.


## 2.6.0 — pagination MVCC ajoutée
- `MvccScanPage` expose les documents, le curseur exclusif et `has_more`.
- `scan_page_at` limite les payloads matérialisés par appel et réutilise un snapshot pour une pagination cohérente.
- Les limites de page (1 à 10 000) sont validées. Tests unitaires ajoutés, non exécutés dans cet environnement.

## Limites après 2.6.0
- `version_index` reste intégralement en RAM ; la pagination borne les résultats et les payloads, pas l'index lui-même.
- Pas de purge d'historique ni de vacuum MVCC : suivi des snapshots actifs et rétention restent nécessaires.
- `Database.documents`, `indexes` et `memberships` restent en RAM ; le B-tree persistant n'est pas encore le répertoire actif transactionnel.
- Les mutations du B-tree reconstruisent toujours une génération entière ; pas encore de WAL multi-pages ni d'intégration BufferPool.

## Validation 2.6.0
- Le code Rust et les tests ont été ajoutés et revus statiquement. `cargo`, `rustc` et `rustfmt` ne sont pas disponibles ici : compilation et tests Rust non exécutés.
- Ne pas considérer cette version comme validée en charge ou prête pour la production avant `cargo test --workspace`, tests de récupération après crash et essais de charge multi-écrivains.


# IQL 2.7.0 — index MVCC paginé expérimental
- Ajout de `DiskMvccIndex`, index de métadonnées de versions triées sur disque, découpé en pages de 4 Kio.
- `open` charge uniquement un répertoire clairsemé ; `read_page` valide le checksum ; `get_visible` résout la version visible à un snapshot.
- Construction temporaire synchronisée puis remplacement du fichier cible.

## Limites 2.7.0
- Le `MvccDatabase` courant n’a pas encore basculé sur `DiskMvccIndex` : son `VersionIndex` demeure en RAM. Il s’agit d’une brique d’intégration, pas encore d’une réduction effective de la mémoire du moteur MVCC.
- La construction reçoit une tranche en mémoire ; l’import streaming et les mutations incrémentales restent à faire.
- Pas de vacuum MVCC ni de suivi de leases de snapshots.

## Validation 2.7.0
- Validation statique et intégrité de l’archive uniquement. `cargo`, `rustc` et `rustfmt` ne sont pas disponibles ici ; aucun test Rust n’est déclaré exécuté.

## IQL 2.8.0

- Paged MVCC index now has a bounded LRU page cache.
- Disk checkpoints carry a source revision.
- Added explicit paged-index checkpoint and lookup APIs on `MvccDatabase`.
- The legacy in-memory MVCC index remains active for default operations.
- Incremental page mutation and safe vacuum remain future work.


## Validation 2.8.0
- ZIP et manifests Cargo validés ; revue statique des sources effectuée.
- `cargo`, `rustc` et `rustfmt` sont absents de l'environnement de livraison : compilation et tests Rust non exécutés.
- Le nouveau chemin paginé est optionnel ; les lectures et commits standards restent indexés par le `VersionIndex` en RAM.


## IQL 2.9.0
- Append-only MVCC delta journal with checksummed commit frames.
- Journal replay and incomplete-tail truncation after restart.
- Explicit `sync_paged_version_index` and consuming `compact` APIs.
- The WAL remains authoritative; index journal is a recoverable derived structure.
- Delta overlay grows in RAM until compaction; default MVCC index is still in RAM.
- Rust compile/tests not executed in this delivery environment.


## 3.0.0
- Snapshot lease tracking and vacuum planning added. Physical reclamation remains disabled. Rust build/tests not run in this environment.


## 3.1.0
- Index MVCC paginé activable pour les lectures ponctuelles.
- Synchronisation incrémentale du journal delta après commit WAL.
- Mode hybride : l'index RAM reste utilisé pour scans, récupération et fallback.
- Vacuum physique toujours désactivé ; compilation/tests Rust non exécutés ici.

## 3.2.0 — vacuum physique et coordination
- `ids_at` et les scans utilisent le chemin paginé lorsque l'index actif couvre le snapshot.
- Vacuum physique : suppression WAL des anciennes versions, conservation de la version d'ancrage et respect des leases ; les transactions épinglent automatiquement leur snapshot.
- Tentative de compaction du WAL et des payloads ; `storage_compacted` expose le résultat.
- L'index paginé actif est désactivé après vacuum et doit être reconstruit.
- Un seul processus propriétaire écrivain est imposé par verrou atomique ; les clients concurrents du processus passent par l'acteur sérialisé.
- L'index mémoire reste utilisé pour récupération, fallback et certaines opérations.
- Compilation/tests Rust et tests de charge non exécutés dans cet environnement.


## 3.3.0 — index MVCC paginé durable par défaut
- `MvccDatabase::open` et `open_idb` récupèrent automatiquement `.mvcc-paged` et son journal `.delta`, les synchronisent avec l'état issu du WAL et activent le chemin paginé.
- Sidecar manquant, incohérent ou corrompu : reconstruction depuis le répertoire récupéré ; fallback mémoire si la reconstruction échoue.
- Les commits continuent d'ajouter les changements au journal dérivé ; vacuum reconstruit le sidecar après reclamation.
- Les lectures ponctuelles et les scans utilisent le chemin paginé par défaut lorsque la révision est couverte.

### Limites non levées
- `VersionIndex` est toujours reconstruit en RAM au démarrage et reste requis pour écritures, conflits optimistes, fallback et statistiques. Le démarrage reste O(nombre de versions) en RAM : ce n'est pas encore un moteur MVCC entièrement disque.
- `visible_records` matérialise encore la liste des identifiants visibles ; un curseur de scan disque borné en mémoire reste à implémenter.
- Les sidecars personnalisés sont sous la responsabilité de l'application.
- Compilation, tests Rust, tests de crash et tests de charge non exécutés ici : aucun statut de réussite n'est revendiqué.


## 3.4.0 — parité de protocole avec Python v8.1 (non compilé)
Ajout dans `idb-server` : opérations `intent.*`, `relation.*`, `runtime.status`, `idb.integrity`, `protocol.hello`,
jetons nommés à portées (`token.*`), enveloppe `auth.bearer`, codes d'erreur Python. Détails et manques restants :
`docs/IDB_PARITY_3.4.0.md`. **Ce code n'a pas été compilé** (seule la syntaxe est vérifiée) ; la dernière base
validée par des tests réels reste celle que vous avez compilée avant 3.4.0.
