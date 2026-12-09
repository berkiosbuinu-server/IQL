# IDB MVCC — 2.0.0

## Objectif

IQL 2.0 ajoute une première couche MVCC (*Multi-Version Concurrency Control*).
Les écritures produisent des versions immuables, les transactions lisent depuis une
révision snapshot et publient leurs changements dans un seul batch WAL atomique.

## Modèle

- `MvccDatabase::snapshot()` capture la révision WAL courante.
- `get_at(snapshot, id)` lit la version la plus récente dont la révision est inférieure
  ou égale au snapshot.
- `scan_at(snapshot)` énumère les documents logiques visibles à cette révision.
- `begin()` démarre une transaction snapshot.
- `MvccTransaction::put/delete` mettent en attente les changements.
- `commit()` publie tous les changements dans un seul batch WAL, sous contrôle de
  révision optimiste. Si la base a changé depuis le snapshot, la transaction entière
  reçoit `RevisionConflict` et doit être relancée par son appelant.
- Les écritures unitaires `MvccDatabase::put/delete` relancent automatiquement les
  conflits de révision jusqu'à 64 tentatives.

## Exemple Rust

```rust
use idb_core::MvccDatabase;

let db = MvccDatabase::open("data/company.idb", 256)?;
let old_snapshot = db.snapshot()?;

db.put("customer-1", br#"{"name":"A"}"#.to_vec())?;

let old_value = db.get_at(old_snapshot, "customer-1")?;
// old_value reflects the version visible at old_snapshot.
```

## Persistance et serveur

Chaque version est un document IDB interne dont la clé contient l'identifiant logique
encodé en hexadécimal et la révision de commit. Les tombstones conservent l'historique
des suppressions. Les versions sont enregistrées dans le WAL existant et survivent au
redémarrage. Les documents directs des bases 1.x restent lisibles comme révision 0 ;
la première écriture MVCC d'un identifiant crée une nouvelle version qui les remplace
logiquement, sans effacer immédiatement l'ancien enregistrement.

Le serveur IDB 2.0 utilise `MvccDatabase` pour les opérations `document.put`,
`document.get`, `document.delete` et `document.batch`. TLS rustls et isolation tenant
sont conservés.

## Évolution de l'index (2.1.0 et 2.2.0)

Depuis IQL 2.1, les lectures utilisent un index ordonné en mémoire
`logical_id -> revision -> payload`, reconstruit à partir des documents durables.
Depuis IQL 2.2, cet index possède un checkpoint persistant dans le sidecar
`.idb.mvcc-index`, protégé par un checksum et associé à la révision WAL.

Le WAL `.idb` reste la source de vérité. Si le sidecar est absent, obsolète ou
corrompu, l'index est reconstruit depuis les enregistrements durables.
Voir `IDB_MVCC_INDEX_2.2.0.md`.

## Limites importantes

- Pas de vacuum/garbage collection : les anciennes versions et tombstones s'accumulent.
  La suppression d'historique doit attendre une politique de rétention et le suivi des
  snapshots actifs.
- Les transactions optimistes conflictuelles échouent explicitement ; l'API transaction
  ne les relance pas automatiquement.
- Les opérations unitaires réessaient jusqu'à 64 conflits, puis renvoient une erreur.
- Le séquenceur WAL reste unique par fichier et le verrou de processus reste exclusif.
  Les clients concurrents partagent un seul acteur d'écriture. Ce n'est pas du
  multi-processus ni de la réplication distribuée.
- Les lectures ponctuelles utilisent maintenant une recherche ordonnée en mémoire.
  `scan_at` parcourt toujours les documents logiques indexés.
- Les checkpoints sérialisent l'index complet (O(nombre de versions)) ; ils sont
  périodiques, et un checkpoint ancien est reconstruit plutôt que rejoué incrémentalement.
- Compilation et tests Rust doivent être exécutés dans un environnement Cargo avant
  tout déploiement de production.


## Opérations IQLP exposées par le serveur

- `database.snapshot` retourne `revision`.
- `document.get_at` reçoit `id` et `snapshot_revision`.
- `document.batch` accepte facultativement `expected_revision`. Si la révision a
  changé depuis la lecture du snapshot, le lot entier est rejeté avec un conflit.

Exemple de séquence :

1. Appeler `database.snapshot` et conserver la révision `R`.
2. Lire chaque document nécessaire avec `document.get_at` et `snapshot_revision: R`.
3. Envoyer `document.batch` avec `expected_revision: R`.
4. Si le serveur répond `database_error` pour conflit de révision, relire et reconstruire
   la transaction ; ne pas rejouer aveuglément un lot dont les décisions dépendent des
   valeurs lues.

Payload batch :

```json
{
  "token": "TENANT_SECRET",
  "expected_revision": 42,
  "operations": [
    {"type": "put", "id": "invoice-001", "value": {"status": "paid"}},
    {"type": "delete", "id": "draft-001"}
  ]
}
```
