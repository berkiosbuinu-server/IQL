# ADR 000-VOCABULAIRE — D0 — Vocabulaire et noms

**Statut :** accepté provisoirement (délégation) — à confirmer par l'auteur  
**Date :** 2026-12-09  
**Coût de revirement :** Irréversible

**Contexte.** La théorie (Tome I) et le code (3.4.0) emploient des noms différents pour les mêmes notions.

**Décision.**
- Théorie : intention `I`, composantes **A** (action), **E** (entité), **C** (contexte), **D** (condition), **K** (connaissance), **R** (relation).
- Produits : **IQL** = *Intent Query Language* ; **IDB** = *Intentional Database*.
- Correspondance des anciens champs : `constraints` → D ; `target` → première entité de E (rôle `cible`) ; `goal` → description de l'objectif (hors identité en v1, voir ADR-002).
- Double nommage accepté en lecture pendant la transition 3.x → 4.0.

**Conséquences.** Tout README, protocole et tome adopte ces noms. Un renommage ultérieur exige un nouvel ADR.
