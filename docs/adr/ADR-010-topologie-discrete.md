# ADR 010 — D10 — Lecture de la topologie : espace discret

**Statut :** proposé — à confirmer par l'auteur  
**Date :** 2026-12-09  
**Coût de revirement :** Faible

**Contexte.** Avec `metric/v1`, chaque intention est isolée (Th. 8.6) : la topologie métrique est discrète, les suites convergentes sont stationnaires, les compacts sont les parties finies, toute fonction est continue (Cor. 8.7). `Ω_I` est complet mais non uniformément discret ni précompact.

**Décision.** La topologie de D6 est conservée, mais le livre et le code s'appuient sur : stabilisation des suites de révisions, fonctions lipschitziennes, requêtes par rayon et plus proches voisins, connexité du graphe des relations externes. Les chapitres 9 à 14 sont reformulés en B9.

**Conséquence.** Aucun code de « limite » ou de « continuité » n'est écrit en B7–B8 ; on y implémente stabilisation, Lipschitz, rayon et graphe.
