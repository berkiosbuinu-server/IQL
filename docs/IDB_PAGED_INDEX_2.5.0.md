# IDB 2.5.0 — index B-tree à lecture paginée

## Ce qui change

`DiskBTree` ne recharge plus toutes les paires clé/valeur dans une `BTreeMap` lors de son ouverture.
L'ouverture valide les pages et conserve uniquement un répertoire clairsemé des feuilles : identifiant de page,
première clé et dernière clé. Les valeurs restent sur disque.

- `try_get(key)` localise la feuille par recherche binaire dans le répertoire clairsemé, lit une page et cherche
  la clé dans cette page.
- `try_range(lower, upper)` ne lit que les feuilles recoupant l'intervalle demandé.
- `for_each_range(lower, upper, callback)` parcourt les résultats sans accumuler la plage complète en mémoire et permet
  un arrêt anticipé.
- `leaf_pages_in_directory()` et `cached_pages()` exposent respectivement le nombre de descripteurs de feuilles
  et de pages résidentes.
- Un cache LRU borné à 64 pages conserve les feuilles récemment utilisées. `cached_pages()` permet de vérifier
  sa taille. La mémoire de lecture devient proportionnelle au nombre de pages (répertoire clairsemé + cache),
  plutôt qu'au nombre total de paires.
- Les erreurs disque sont retournées par les API `try_*`. Les wrappers historiques `get` et `range` restent
  disponibles pour compatibilité, mais ils masquent une erreur disque (`None` / liste vide) : préférer `try_*`.

## Limites conservées — ne pas confondre avec un B-tree transactionnel complet

- **Les écritures reconstruisent encore une génération complète**. `insert`, `insert_many` et `remove` relisent
  les feuilles et matérialisent temporairement toutes les entrées avant de réécrire l'arbre. La lecture à froid
  est bornée en mémoire, mais une grosse opération d'écriture peut encore consommer O(nombre d'entrées) en RAM
  et O(taille de l'index) en I/O.
- Les pages internes sont validées à l'ouverture ; le répertoire de feuilles est utilisé pour les lectures.
  Le format ne fournit pas encore de mises à jour locales avec split/merge et WAL multi-pages.
- `Database.documents`, `Database.indexes`, `Database.memberships` et `MvccDatabase.version_index` restent
  des structures en RAM. `build_persistent_index()` produit un index persistant exporté, mais ne remplace pas
  encore les structures actives du moteur. Cette version ne prétend donc pas supprimer la limite mémoire du
  répertoire principal ni des index secondaires actifs.
- Le `BufferPool`/`PageManager` du dépôt utilise un format de page distinct (`IDPM`/`IDPG`). Il n'est pas encore
  branché sur le format `IDBT` du B-tree. Le cache LRU de `DiskBTree` est borné, mais il ne faut pas annoncer
  que le buffer pool générique est intégré à cet index.
- Le MVCC conserve l'état de chaque version en RAM et aucune ancienne version n'est purgée. La collecte sûre
  exige un suivi durable des snapshots/lecteurs actifs.

## Validation requise

Les tests unitaires ajoutés couvrent le chargement de 20 000 clés, les recherches paginées, le cache borné et la
propagation d'une corruption détectée à la lecture. Le workspace complet doit être compilé et testé sous Windows
et Linux avant toute qualification de production. Aucun résultat `cargo test` n'est revendiqué pour cette archive.

## Étape suivante

1. Écritures B-tree locales (split/merge), journalisées et atomiques, sans reconstruire tout l'index.
2. Intégration du B-tree comme répertoire actif des documents et comme index secondaire actif, avec commits
   cohérents avec le WAL principal.
3. Conversion de l'index MVCC en index paginé, puis suivi de snapshots et vacuum sûr.
4. Intégration du `BufferPool` au même format de page, ou convergence des formats `IDBT` et `IDPG`.
