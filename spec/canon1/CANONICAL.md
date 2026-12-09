# Contrat v1 — forme canonique et identité d'une intention (`canon1`)

Statut : **provisoire** (voir `../adr/`), à confirmer par l'auteur avant la porte G1.

## 1. Document d'entrée

Objet JSON avec les clés suivantes (toute autre clé est refusée, sauf dans `meta`) :

| Clé | Type | Rôle |
|---|---|---|
| `id` | chaîne non vide, facultatif | identifiant logique, **hors identité** |
| `revision` | entier ≥ 1, facultatif | **hors identité** |
| `meta` | objet, facultatif | priorité, confiance, preuves, dates… **hors identité**, non validé |
| `domain` | identifiant | domaine ; **dans l'identité** (`dom`) |
| `A` | terme d'action | voir 3 |
| `E` | liste de `{role, ref}` | entités, `ref` = `entity:<id>` |
| `C` | objet identifiant → scalaire | contexte (clés déclarées stables) |
| `D` | liste de `{kind, severity, expr}` | conditions |
| `K` | liste de `fact:<id>` | connaissances par référence |
| `R` | liste de `{type, from, to}` | relations **internes** |

`domain, A, E, C, D, K, R` sont obligatoires (listes et objets peuvent être vides).

## 2. Types de base

- **identifiant** : `^[a-z][a-z0-9_]{0,63}$` (verbes, rôles, types, clés de `C` et de `params`, domaine).
- **référence** : `^(entity|fact|intent):[A-Za-z0-9_.\-/]{1,128}$` ; dans `E` seul `entity:` est admis, dans `K` seul `fact:`.
- **scalaire** : chaîne, entier, booléen ou `null`.
- **entier** : valeur absolue ≤ 2^53 − 1. **Dans les composantes de l'identité (`domain, A, E, C, D, K, R`), tout littéral numérique contenant `.`, `e` ou `E` est refusé (`E_FLOAT`), même s'il est entier (`1.0`).** Un décimal s'écrit comme chaîne (`"0.80"`). Dans `meta`, les nombres à virgule sont libres (une confiance de `0.8` y est normale). Un entier hors de ±(2^53 − 1) est refusé (`E_RANGE`) même quand le moteur d'analyse le lit sans perte.
- **chaîne** : UTF-8 bien formé (pas de demi-paire de substitution), sans U+0000, normalisée en **NFC**. Version Unicode de référence : 15.1.
- **slot** (pour `R`) : `^(A|C|D|E|K)(\[[a-z0-9_]+\])?$`.
- `kind` ∈ `deadline, budget, exclusion, permission, invariant, custom` ; `severity` ∈ `hard, soft`.
- `expr` : après NFC et suppression des espaces de bord (**uniquement** espace, tab, LF, CR), longueur 1 à 1000.

## 3. Terme d'action

- atome : `{"verb": id, "params": {id: scalaire}}` (`params` facultatif en entrée, toujours présent en sortie).
- composé : `{"op": "seq"|"par", "args": [terme, ...]}`, au moins un argument.

Normalisation : (1) normaliser les arguments ; (2) **aplatir** (`seq` dans `seq`, `par` dans `par`) ; (3) pour `par`, **trier** les arguments par octets UTF-8 de leur forme canonique (doublons conservés) ; (4) un composé à un seul argument est remplacé par cet argument.

## 4. Noyau canonique

```
core = { "A": …, "C": …, "D": […], "E": […], "K": […], "R": […], "dom": domain }
```

Les listes `D, E, K, R` sont des **ensembles** : chaque élément est mis en forme canonique, puis trié par octets UTF-8 de sa sérialisation, doublons supprimés.

## 5. Sérialisation et empreinte

- Sérialisation JSON canonique **RFC 8785 (JCS)** : pas d'espaces ; clés d'objet triées (toutes les clés sont des identifiants ASCII, donc l'ordre JCS = l'ordre des octets) ; chaînes échappées comme `JSON.stringify` (`\b \t \n \f \r \" \\`, autres contrôles < 0x20 en `\u00xx` minuscule, aucun autre échappement) ; entiers en décimal sans zéros inutiles.
- `iid = "canon1:sha256:" + hex_minuscule(SHA-256(UTF-8(sérialisation du noyau)))`.

## 6. Propriétés exigées (testées)

1. **Idempotence** : normaliser la forme canonique redonne la même forme.
2. **Invariance** : l'ordre des éléments d'un ensemble, des arguments d'un `par`, les méta-données, `id`, `revision` n'altèrent pas `iid`.
3. **Sensibilité** : changer une valeur de A, E, C, D, K, R ou du domaine change `iid` ; l'ordre d'un `seq` compte.
4. **Interopérabilité** : deux implémentations indépendantes (Python, JavaScript) donnent les mêmes sorties sur tous les vecteurs (`vectors/vectors.json`).

## 7. Codes d'erreur

`E_MISSING, E_STRUCT, E_ID, E_REF, E_SCALAR, E_FLOAT, E_RANGE, E_ENUM, E_EXPR, E_STRING, E_ACTION`.

## 8. Limites connues de la v1

- Les expressions de condition ne sont pas analysées : deux écritures différentes d'une même expression donnent deux identités.
- Pas d'opérateur de choix ni de boucle dans les actions.
- Dépendance à la version Unicode de la normalisation NFC (figer 15.1 ; tester à chaque mise à jour du runtime).
