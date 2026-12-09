# Rapport d'exécution — A0, B1, B2 (IQL/IDB)

Date : 2026-12-09. Statut des décisions D0–D8 : acceptées provisoirement par délégation, à confirmer par l'auteur (porte G1).

## A0 — Santé du code (idb-core 3.4.0 → 3.4.1)
- Seule la crate `idb-core` (sans dépendances) a pu être compilée : le réseau est coupé ici, donc `iql-core`, `iql-natural`, `iql-autonomous`, `iqlp`, `idb-server` n'ont **pas** été compilées.
- 6 erreurs de compilation corrigées (séquences `\n` littérales, `put_u64` manquant, accolades du module de tests).
- 2 tests périmés (hypothèses 2.9.0) mis à jour ; le code était correct.
- **Vrai bogue trouvé** : l'ajout dans l'index MVCC paginé (sidecar) pouvait se faire dans le désordre et l'erreur était ignorée, d'où des documents invisibles après réouverture. Correctif : verrou d'ordre de commit + désactivation de l'index paginé en cas d'échec d'ajout. Deux tests ajoutés (dont un déterministe qui échoue sans le correctif).
- Résultat : 104 tests verts, plus de 10 exécutions consécutives.
- Constat ouvert : sous 32 écrivains concurrents, `put`/`delete` échouent explicitement (« retry limit reached », limite de 64). Échec bruyant, pas de perte, mais à traiter (backoff).
- 334 écarts rustfmt : à faire dans un commit de formatage séparé. Clippy non trié.
- Patch : `A0/idb-core_3.4.1_fixes.patch` (s'applique proprement sur l'arbre 3.4.0).

## B1 — Registre ADR
`adr/ADR-000…008` + `README.md` (vocabulaire, structure d'action, identité, distances, poids, évaluation, topologie, forme canonique, appartenance à Ω_I).

## B2 — Contrat d'identité canon1
- Spécification `contract/CANONICAL.md` (JCS RFC 8785, SHA-256, NFC, entiers seuls dans l'identité, flottants autorisés **uniquement dans `meta`**), schéma JSON, deux implémentations (Python, JavaScript), 44 vecteurs (26 valides, 18 invalides).
- 9 tests verts : vecteurs, idempotence (3000 documents), invariance (3000), sensibilité (14000), cross-check `sha256sum`, différentiel Python/JS sur 3044 documents ; JS rejoue 44/44.
- Limites : les deux implémentations sont du même auteur (pas un tiers indépendant) ; la normalisation NFC dépend de la version Unicode (15.1).

## Prochaine étape
Porte G1 : l'auteur confirme D0, D1, D2, D7, D8. Ensuite B3 (noyau formel du Tome I v2) puis B4 (identité en Rust, sur ce contrat).
