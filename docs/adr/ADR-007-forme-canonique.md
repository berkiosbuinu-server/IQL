# ADR 007-FORME-CANONIQUE — D7 — Forme canonique et empreinte

**Statut :** accepté provisoirement (délégation) — à confirmer par l'auteur  
**Date :** 2026-12-09  
**Coût de revirement :** Irréversible

**Décision.** Voir `contract/CANONICAL.md` (spécification complète). Résumé : JSON canonique RFC 8785 (JCS), UTF-8 NFC, ensembles triés par octets canoniques sans doublons, entiers uniquement (décimaux = chaînes), SHA-256, préfixe de version `canon1`.

**Propriété exigée.** Idempotence : canoniser deux fois = canoniser une fois (testée).
