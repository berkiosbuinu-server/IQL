# ADR 002-IDENTITE — D2 — Identité d'une intention

**Statut :** accepté provisoirement (délégation) — à confirmer par l'auteur  
**Date :** 2026-12-09  
**Coût de revirement :** Irréversible

**Décision.**
- Identité mathématique `iid` = `canon1:sha256:` + SHA-256 (hex minuscule) de la forme canonique du **noyau** `{A, C, D, E, K, R, dom}`.
- `dom` (domaine) fait partie du noyau : le même contenu dans deux domaines est deux intentions.
- **E** et **K** entrent par **référence** (identifiants), jamais par contenu.
- **R** du noyau = relations **internes** (entre composantes de l'intention). Les relations **externes** (vers d'autres intentions) sont des arêtes de graphe, **hors identité**.
- **C** ne contient que des clés déclarées stables ; les observations volatiles vont dans les preuves.
- **Hors identité (méta-données)** : `id`, `revision`, `priority`, `confidence`, `evidence`, `goal`, dates, auteur.
- L'identifiant logique `id` est stable ; ses révisions MVCC forment la suite `(I_n)` de la théorie.

**Conséquences.** Modifier un attribut d'entité, corriger un fait ou ajouter un lien externe ne change pas `iid`. Changer une condition D change `iid` (conforme au chapitre 6 du Tome I).

**Limite connue.** Les expressions de condition sont comparées octet par octet après NFC et suppression des espaces de bord : deux écritures différentes d'une même expression donnent deux identités. Une forme canonique par analyse syntaxique viendra avec `canon2`.
