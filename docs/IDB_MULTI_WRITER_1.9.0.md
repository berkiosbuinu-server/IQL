# IDB multi-writer — 1.9.0

## Modèle de concurrence

`ConcurrentDatabase` fournit une interface clonable et thread-safe pour plusieurs
producteurs simultanés. Chaque producteur soumet ses opérations à une file bornée.
Un acteur propriétaire de `Database` consomme cette file et écrit dans le WAL selon
un ordre unique. Cela donne un ordre de commit linéarisable et évite les écritures
concurrentes non coordonnées sur le fichier.

Ce modèle est un **multi-écrivains côté clients**, avec **un séquenceur de commit par
base**. Il ne signifie pas plusieurs processus écrivant indépendamment le même fichier.
Le verrou de processus IDB demeure actif et interdit l'ouverture concurrente de la
même base par plusieurs serveurs. Ne pas supprimer le fichier de verrouillage pendant
que le serveur fonctionne.

La file bornée fournit de la contre-pression : quand elle est pleine, les appels
producteurs attendent au lieu de faire croître indéfiniment la mémoire.

## API Rust

```rust
use idb_core::{ConcurrentDatabase, IndexEntry};

let db = ConcurrentDatabase::open("data/company.idb", 256)?;
let revision = db.put(
    "invoice-001",
    br#"{"total":125}"#.to_vec(),
    &[IndexEntry::new("type", "invoice")],
)?;
println!("Committed at revision {revision}");
```

Les handles peuvent être clonés et transmis à plusieurs threads. Les appels
`put`, `delete`, `get`, `stats` et `batch` sont synchronisés par le même acteur.

## Transactions multi-documents

`batch` regroupe plusieurs opérations `put`/`delete` dans une seule opération WAL.
Le lot est validé en une seule révision et récupéré comme une unité après redémarrage.
Le serveur IQLP expose `document.batch`, limité à 1 000 opérations par requête.

Exemple de payload :

```json
{
  "token": "TENANT_SECRET",
  "operations": [
    {"type": "put", "id": "invoice-001", "value": {"total": 125}},
    {"type": "put", "id": "invoice-002", "value": {"total": 240}},
    {"type": "delete", "id": "draft-001"}
  ]
}
```

## Limites à ne pas confondre

- Les producteurs sont concurrents ; les commits d'une même base restent sérialisés.
- Les lectures passent actuellement par la même file que les écritures : pas encore
  de lecteurs parallèles ni de MVCC.
- Une base reste détenue par un seul processus. Pas de multi-processus/multi-hôte.
- Le serveur TLS de 1.8 reste disponible et indépendant de cette file.
- Les performances, le débit et la latence doivent être mesurés sur la machine cible.
- Compiler et exécuter les tests Rust avec Cargo avant tout usage en production.
