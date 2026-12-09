# ADR 001-STRUCTURE-ACTION — D1 — Structure de l'action A

**Statut :** accepté provisoirement (délégation) — à confirmer par l'auteur  
**Date :** 2026-12-09  
**Coût de revirement :** Coûteux

**Décision.** `A` est un **terme d'action** : atome, séquence ou parallèle.
- atome : `{"verb": id, "params": {id: scalaire}}`
- séquence : `{"op":"seq","args":[A,...]}` (l'ordre compte)
- parallèle : `{"op":"par","args":[A,...]}` (multi-ensemble, ordre sans effet)

**Forme canonique.** Aplatissement (`seq` dans `seq`, `par` dans `par`), un terme à un seul argument est remplacé par cet argument, les arguments d'un `par` sont triés par octets canoniques, doublons conservés.

**Conséquences.** Une intention à « plusieurs actions » est une action composée. Autres opérateurs (choix, boucle) : extension versionnée (`canon2`), hors v1.
