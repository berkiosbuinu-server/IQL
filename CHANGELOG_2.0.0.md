# IQL 2.0.0

- Première couche MVCC avec versions immuables par document.
- Snapshots de lecture identifiés par révision WAL.
- Lecture historique `get_at` et `scan_at`.
- Transactions snapshot avec staging `put/delete`.
- Commit atomique par batch WAL avec contrôle optimiste de révision.
- Tombstones pour conserver l'historique des suppressions.
- Retry automatique (64 tentatives max) des écritures unitaires sous conflit.
- Serveur IDB migré sur `MvccDatabase` ; ajout IQLP `database.snapshot` et `document.get_at`.
- `document.batch` accepte `expected_revision` pour le contrôle optimiste côté client.
- TLS rustls et isolation multi-tenant conservés.

Limites : sélection des versions par scan, aucune collecte d'historique, séquenceur WAL
unique par base, pas de multi-processus ni de réplication distribuée.
