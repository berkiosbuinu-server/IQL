# IQL 2.5.0

## IDB Core
- `DiskBTree` ne garde plus l'ensemble des paires clé/valeur en RAM après ouverture.
- Changement d’API : `DiskBTree::get` renvoie une valeur possédée (`Option<Vec<u8>>`) plutôt qu’une référence (`Option<&[u8]>`), car les données sont chargées depuis la page disque. Les appels sensibles aux erreurs doivent utiliser `try_get`.
- Ajout d'un répertoire clairsemé de feuilles et de lectures paginées (`try_get`, `try_range`).
- Ajout d'un cache LRU de pages borné à 64 pages et de `cached_pages()`.
- Ajout de `for_each_range` pour parcourir une plage sans matérialiser tous les résultats.
- Ajout de `Database::find_in_persistent_index` pour consulter un index secondaire exporté.
- Ajout de tests couvrant 20 000 clés, la limite du cache et les erreurs de lecture sur page corrompue.
- Les mutations reconstruisent encore une génération entière : elles ne sont pas encore des modifications locales B+tree.
- Le répertoire principal, les index secondaires actifs et l'index d'état MVCC restent en RAM.

## Validation
- Archive source fournie en 2.4.0 utilisée comme base.
- Compilation Rust et tests workspace non exécutés dans l'environnement de livraison (outilchain Rust indisponible).
