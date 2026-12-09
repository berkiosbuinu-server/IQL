# ADR 004-POIDS — D4 — Poids de la métrique canonique

**Statut :** accepté provisoirement (délégation) — à confirmer par l'auteur  
**Date :** 2026-12-09  
**Coût de revirement :** Réversible (versionné)

**Décision.** Poids strictement positifs, plancher 0,01, somme 1, défaut 1/6. Poids par domaine déclarés dans le pack, avec le même plancher.

**Raison.** Avec un poids nul, M2 (identité des indiscernables) peut échouer : on obtient une pseudo-métrique. À corriger dans le Théorème 8.5.1 du Tome I (« positifs ou nuls » → « strictement positifs »).
