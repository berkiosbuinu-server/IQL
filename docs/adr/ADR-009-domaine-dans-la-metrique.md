# ADR 009 — D9 — Le domaine entre dans la métrique

**Statut :** proposé — à confirmer par l'auteur  
**Date :** 2026-12-09  
**Coût de revirement :** Réversible (versionné `metric/v1`)

**Contexte.** Le domaine fait partie de l'identité (ADR-002). Une métrique qui l'ignorerait donnerait la distance 0 à deux intentions d'identités différentes : l'axiome M2 échoue (Prop. 8.5 du noyau formel ; test `test_domain_must_be_part_of_the_metric`).

**Décision.** `d(I,J) = 1` si les domaines diffèrent ; sinon somme pondérée des six distances élémentaires (poids > 0). C'est une distance (Th. 8.3).

**Conséquence.** Les requêtes de proximité (`WITHIN`, `NEAREST`) restent dans un domaine tant que le rayon est < 1.
