# ADR 008-APPARTENANCE-OMEGA — D8 — Appartenance à Ω_I

**Statut :** accepté provisoirement (délégation) — à confirmer par l'auteur  
**Date :** 2026-12-09  
**Coût de revirement :** Coûteux

**Décision.** Deux niveaux emboîtés.
- `Ω_I` : intentions **structurellement valides** (schéma `contract/intention.schema.json` + règles de `CANONICAL.md`), imposé **à l'écriture**.
- `Ω_I^domaine ⊆ Ω_I` : admissibles dans un domaine (pack) ; intégrité référentielle et règles de domaine **vérifiées par `CHECK`**, enregistrées comme statut, non imposées à l'écriture.

**Conséquence (complétude, chap. 13).** Toute limite produite par un raffinement doit repasser la validation structurelle.
