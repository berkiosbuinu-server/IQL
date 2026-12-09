# IDB 2.6.0 — pagination MVCC à snapshot stable

## Objectif

Éviter de matérialiser la totalité des documents et de leurs payloads lorsqu'un client parcourt une grande base. Cette version ajoute une API de lecture paginée sur un `Snapshot` existant.

## API

```rust
let snapshot = db.snapshot()?;
let mut cursor: Option<String> = None;
loop {
    let page = db.scan_page_at(snapshot, cursor.as_deref(), 500)?;
    for document in page.documents {
        // traiter le document puis le libérer
    }
    if !page.has_more { break; }
    cursor = page.next_cursor;
}
```

- `after_id` est un curseur exclusif ordonné lexicographiquement.
- `limit` doit être compris entre 1 et 10 000.
- `next_cursor` correspond au dernier document retourné.
- `has_more` indique qu'au moins un autre document visible existait dans ce snapshot.
- Le même `Snapshot` doit être réutilisé sur toutes les pages pour conserver une vue cohérente malgré les écritures concurrentes.
- Les suppressions MVCC sont ignorées selon la révision du snapshot.
- Les payloads matérialisés par un appel sont bornés par `limit`, au lieu de charger toute la base.

## Compatibilité

`scan`, `scan_at`, `ids_at`, `get` et `get_at` restent disponibles. `scan_at` continue de retourner un `Vec<Document>` complet et n'est donc pas adapté aux très grandes bases ; préférer `scan_page_at`.

## Limites importantes

Cette API borne la mémoire des résultats d'une lecture paginée, mais **ne rend pas encore l'index MVCC lui-même paginé**. `version_index` reste un `BTreeMap` complet en RAM. L'index disque B-tree de 2.5.0 reste un artefact consultable, pas encore le répertoire actif transactionnel du stockage.

Aucune ancienne version n'est purgée. Le vacuum exige d'abord le suivi des snapshots/lecteurs actifs, une frontière de rétention explicite et un protocole de récupération crash-safe. Ces opérations ne sont pas incluses ici.

Les écritures du `DiskBTree` continuent de reconstruire une génération entière. Le WAL multi-pages et l'intégration du `BufferPool` restent des travaux séparés.
