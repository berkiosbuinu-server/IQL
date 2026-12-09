# Parité du serveur Rust avec la référence Python v8.1 (3.4.0)

Objectif : un client écrit pour le serveur Python (`iql.client.Client`, `iqlsdk`, l'application tkinter de gestion
des utilisateurs, EgliseControl) doit pouvoir parler au serveur Rust **sans changement de protocole**.

## Ce qui est maintenant couvert

| Python v8.1 | Rust 3.4.0 | Remarque |
|---|---|---|
| enveloppe `auth: {"bearer": …}` | oui | `payload.token` reste accepté (anciens clients) |
| codes d'erreur `UNAUTHENTICATED FORBIDDEN NOT_FOUND CONFLICT INVALID_ARGUMENT UNKNOWN_OPERATION BAD_REQUEST INTERNAL` | oui | remplacent les anciens codes en minuscules (`RATE_LIMITED`, `SERVER_BUSY` en plus) |
| `protocol.hello`, `runtime.status`, `idb.integrity` | oui | `runtime.status` : compteurs intents / relations / documents |
| `intent.create / get / update / delete / list` | oui | verrou optimiste `expected_revision`, `revision` incrémentée par le serveur, doublon → `CONFLICT` |
| `intent.query` (IQL `FIND INTENTS … WHERE/FOLLOW RELATION/ORDER BY/LIMIT`) | oui | instruction sur une ligne acceptée (`normalize`) ; champs `context.x` / `constraints.x` en plus ; `explain: true` renvoie le plan seul |
| `intent.explain` | partiel | intention + relations sortantes/entrantes + conflits déclarés ; **pas** l'inférence |
| `relation.create / list` | oui | 9 types, poids 0..1, pas d'auto-relation, doublon → `CONFLICT`, extrémités obligatoires ; supprimer une intention supprime ses relations |
| portées `read / write / admin` | oui | jetons du manifeste = `admin` |
| jetons nommés, hachés (SHA-256), expirables, révocables, stockés dans la base | oui | `token.create / list / revoke` (admin) ; révocation immédiate ; survivent au redémarrage |
| requêtes génériques sur documents (`document.query / count / aggregate`) | oui (en plus) | voir `IDB_QUERY_2.3.0.md` |

Les documents internes sont rangés sous `intent:<id>`, `relation:…` et `_sys:token:<nom>`. Les identifiants `_sys:`
sont **interdits** via `document.*` (sinon un jeton `write` pourrait fabriquer un jeton) et masqués des requêtes.

## Ce qui manque encore (honnêtement)

- **Commandes de raisonnement** `EXPLAIN / INFER / COMPARE / RESOLVE`, plans, actions, événements, connaissance,
  agents, mémoire : présents en Python, non branchés dans le serveur Rust (la caisse `iql-autonomous` existe mais n'est pas exposée).
- **SecurityManager** (utilisateurs, rôles RBAC fins, coffre séparé, journal d'audit) : le Rust n'a que tenants + 3 portées.
- **Syntaxe `IN`** : le parseur Rust attend `IN ('a','b')` (parenthèses) ; Python `IN ['a','b']` (crochets).
- **Paramètres typés `$nom`** : gérés par `iql-core`, pas encore exposés par `intent.query`.
- **`evidence`** : le Rust impose `{source, statement, confidence}` ; Python accepte tout objet.
- **Format de fichier** : le `.idb` Rust (WAL + pages) n'est pas le même que le fichier unique Python ; pas de `idb convert` entre les deux.
- **Plusieurs processus écrivains** sur un même fichier : non (un seul serveur par base, comme prévu).
- **CLI** `idb token …` : remplacé par les opérations `token.*` du serveur (le serveur détient le verrou de la base).
- **Scan complet** à chaque requête (pas d'index secondaire côté serveur).

## Vérification de bout en bout

`python tools/parity_check.py --port 7400 --token <jeton admin du manifeste>` (base jetable) exécute la même
séquence que le test unitaire `intents_relations_iql_and_token_scopes` contre un vrai serveur.
