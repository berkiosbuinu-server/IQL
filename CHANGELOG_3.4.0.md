# IQL 3.4.0 — parité de protocole avec Python v8.1 (NON COMPILÉ)

## idb-server
- Opérations `protocol.hello`, `runtime.status`, `idb.integrity`, `intent.create/get/update/delete/list/query/explain`, `relation.create/list`, `token.create/list/revoke`.
- Authentification par `auth.bearer` (et `payload.token` pour compatibilité) ; portées `read < write < admin` vérifiées avant toute opération.
- Jetons nommés (SHA-256, expiration, révocation) stockés dans la base du tenant, cache mémoire au démarrage.
- Codes d'erreur alignés sur Python (`UNAUTHENTICATED`, `FORBIDDEN`, `NOT_FOUND`, `CONFLICT`, `INVALID_ARGUMENT`, `UNKNOWN_OPERATION`, `BAD_REQUEST`, `INTERNAL`). **Changement incompatible** pour les clients qui testaient les anciens codes en minuscules.
- Identifiants `_sys:` réservés (refusés par `document.*`, invisibles des requêtes).
- Nouveaux modules `intent_ops.rs` (validation, IQL, relations), `auth.rs` (portées, jetons) ; tests unitaires + test de bout en bout du gestionnaire.
## iqlp
- `Request.auth` (enveloppe d'authentification) ; codes d'erreur de trame `BAD_REQUEST`.
## Dépendances
- `sha2 0.10`, `getrandom 0.2`, `iql-core` ajoutés à `idb-server` (nécessitent un accès réseau à crates.io au prochain build).
## Outils
- `tools/parity_check.py` : vérification de bout en bout contre un serveur en marche.
## Validation
- Écrit sans toolchain Rust opérationnelle : vérifié par `rustfmt` (syntaxe) uniquement. À compiler et tester : `cargo test --workspace --no-fail-fast`.
