# IDB Server — 1.8.0

## TLS intégré

Le serveur accepte directement TLS via `rustls` (TLS 1.2 et TLS 1.3 selon la négociation).
La configuration `tls` du manifeste charge une chaîne de certificats PEM et une clé privée
PEM au démarrage. Si `tls` est absent, le transport reste en TCP clair : cette option est
réservée au développement ou à un réseau privé de confiance. Ne jamais exposer ce mode
sur Internet.

```json
{
  "bind": "0.0.0.0:7400",
  "tls": {
    "certificate_chain": "/etc/iql/certs/fullchain.pem",
    "private_key": "/etc/iql/certs/privkey.pem"
  },
  "max_connections": 512,
  "max_requests_per_tenant": 64,
  "tenants": [
    {
      "id": "company_001",
      "token": "REPLACE_WITH_A_LONG_RANDOM_SECRET",
      "database_path": "data/company_001.idb"
    }
  ]
}
```

Créer ou obtenir un certificat valide (par exemple Let's Encrypt avec Certbot), puis fournir
`fullchain.pem` et `privkey.pem`. Protéger la clé privée avec des permissions strictes.
Le serveur ne journalise pas les jetons. Le client doit vérifier le certificat et le nom DNS
du serveur ; ne jamais désactiver la validation TLS.

## Fonctionnalités héritées de 1.7.0

- Serveur multi-sessions IQLP/1, authentification par jeton et base distincte par tenant.
- Opérations `ping`, `document.put`, `document.get`, `document.delete`, `database.stats`.
- Limites de connexions et de requêtes par tenant.
- Délais de lecture et d'écriture.

## Limites

- TLS ne fournit pas encore l'authentification mutuelle client (mTLS), le renouvellement
  automatique des certificats, ni leur rotation à chaud.
- Les jetons restent des secrets porteurs dans le manifeste ; prévoir un gestionnaire de secrets.
- Un processus possède les bases ; les opérations d'un tenant sont sérialisées par mutex.
- Aucun benchmark ne certifie un nombre précis de connexions ou de requêtes.
- Compiler et exécuter les tests Rust avec Cargo avant tout déploiement en production.


## Mise à jour 1.9.0 — écrivains concurrents

Le serveur IDB utilise désormais `ConcurrentDatabase` : plusieurs sessions peuvent
soumettre des écritures simultanément. Une file bornée par entreprise transmet les
commandes à un séquenceur WAL unique, ce qui conserve l'ordre des commits et les
transactions batch atomiques. Voir `IDB_MULTI_WRITER_1.9.0.md`.

Cela ne permet pas à plusieurs processus ou serveurs de modifier le même fichier IDB.


## Mise à jour 2.0.0 — MVCC

Le serveur ouvre désormais chaque base avec `MvccDatabase`. Les opérations simples
créent des versions immuables, `document.get` lit la dernière version, et
`document.batch` publie toutes les modifications dans une révision atomique. Les
anciennes versions restent disponibles via l'API Rust `get_at(snapshot, id)`.

`database.stats` distingue maintenant `documents` (documents logiques visibles)
de `document_versions` (historique stocké).
