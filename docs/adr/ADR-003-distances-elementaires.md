# ADR 003-DISTANCES-ELEMENTAIRES — D3 — Distances élémentaires

**Statut :** accepté provisoirement (délégation) — à confirmer par l'auteur  
**Date :** 2026-12-09  
**Coût de revirement :** Réversible (versionné)

**Décision (`metric/v1`).** `d_E, d_K, d_D, d_R` : distance de Jaccard sur ensembles canoniques (`d(∅,∅)=0`). `d_C` : Jaccard sur les clés combiné à une distance par clé (0/1 ou écart normalisé). `d_A` : distance d'édition normalisée de manière métrique (type Yujian–Bo) sur la séquence canonique de jetons.

**Statut.** Proposé, à confirmer par les tests M1–M4 avant la porte G5. Toute modification crée `metric/v2`.
