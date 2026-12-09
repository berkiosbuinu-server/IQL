# IQL 2.6.0

## Ajouté
- `MvccScanPage`, résultat paginé contenant les documents, un curseur exclusif et `has_more`.
- `MvccDatabase::scan_page_at(snapshot, after_id, limit)` pour parcourir une base par lots bornés sur une révision stable.
- Validation stricte de la taille de page (1 à 10 000 documents).
- Tests de pagination avec insertions/suppressions après capture du snapshot, et tests des limites de page.

## Compatibilité
- Les API MVCC existantes restent disponibles ; aucune signature existante n'est supprimée.
- `scan_at` conserve son comportement matérialisant l'ensemble des résultats. Pour les grandes bases, utiliser `scan_page_at`.

## Limites non résolues
- L'index MVCC est encore entièrement en RAM.
- Les anciennes versions ne sont pas purgées ; aucun vacuum n'est activé.
- Le B-tree actif n'est pas encore le répertoire transactionnel principal de `Database`.
- Les écritures du B-tree reconstruisent encore la génération entière.
- L'intégration WAL multi-pages et BufferPool n'est pas incluse.
