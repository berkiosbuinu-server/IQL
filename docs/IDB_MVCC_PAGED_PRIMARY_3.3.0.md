# IQL 3.3.0 — index MVCC paginé durable par défaut

## Fichiers

Pour une base `store.idb`, le chemin automatique est :

- `store.idb.mvcc-paged` : checkpoint paginé avec répertoire de pages clairsemé ;
- `store.idb.mvcc-paged.delta` : journal append-only des métadonnées MVCC depuis le checkpoint ;
- `store.idb` et son WAL : source de vérité des payloads et commits.

## Ouverture et récupération

`MvccDatabase::open` et `open_idb` tentent d'ouvrir le checkpoint et de rejouer le journal. Si l'index est valide mais en retard, les métadonnées manquantes sont synchronisées depuis le répertoire récupéré du WAL. Si le checkpoint/journal est absent, illisible, incohérent ou en avance sur la base, le moteur reconstruit un checkpoint paginé et un journal vide. Une erreur de sidecar n'empêche pas l'ouverture de la base : le chemin mémoire reste disponible en fallback.

Le sidecar est automatiquement activé comme chemin de lecture. Les lectures ponctuelles et l'énumération des identifiants visibles/scans l'utilisent quand sa révision couvre le snapshot demandé. Les commits WAL réussis ajoutent ensuite les changements au journal delta.

## Vacuum

Après suppression physique et tentative de compaction, le moteur reconstruit le sidecar par défaut à partir des versions restantes, à la révision du commit de vacuum, puis le réactive. Cela évite de réutiliser un checkpoint contenant des versions supprimées.

## Limites importantes

- Le WAL est toujours autoritaire ; le sidecar est un index dérivé et reconstructible.
- Le répertoire MVCC en mémoire est encore reconstruit au démarrage. Il reste utilisé pour les écritures, les conflits optimistes, la récupération, les statistiques et le fallback. La consommation RAM de démarrage reste donc O(nombre de versions).
- Les API de lecture paginée évitent de dépendre de la map mémoire pour leur chemin de lecture, mais l'énumération visible renvoie encore un `Vec` d'identifiants. Un curseur disque véritablement borné en mémoire reste à faire.
- Les sidecars personnalisés activés explicitement ne sont pas automatiquement gérés comme le sidecar par défaut.
- Aucune compilation/test Rust n'est revendiqué dans cet environnement sans `cargo`/`rustc`. Exécuter `cargo fmt --all -- --check` et `cargo test --workspace`, puis des tests de crash/reprise et de charge avant production.
