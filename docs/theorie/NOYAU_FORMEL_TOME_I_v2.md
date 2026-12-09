---
title: "Noyau formel"
lang: fr
documentclass: article
classoption: [11pt, a4paper]
geometry: [margin=2.3cm]
toc: true
toc-depth: 2
numbersections: false
colorlinks: true
linkcolor: NavyBlue
urlcolor: NavyBlue
---

\newpage

# Statut et conventions

Ce document est le **noyau formel du Tome I, version 2** (phase B3 de l'ordre de travail). Il reprend les chapitres 6 (objets), 7 (espaces) et 8 (métrique) sous une forme compacte, alignée sur les décisions D0 à D8 (confirmées le 9 décembre 2026) et sur le contrat `canon1`. Il ne contient que ce qui est **démontré** ou **vérifié par un programme**. Chaque énoncé porte un repère de vérification :

- **[V]** vérifié par un test du dépôt (fichier et nom du test indiqués) ;
- **[P]** démontré ci-dessous ;
- **[H]** dépend d'une hypothèse explicite (par exemple la résistance aux collisions de SHA-256).

**Conventions.** Une intention est $I=(A,E,C,D,K,R)$ dans un domaine $\mathrm{dom}(I)$ (ADR-000, ADR-002). Les listes $E,D,K,R$ sont des **ensembles finis**, $C$ est une fonction partielle finie des clés vers des scalaires, $A$ est un terme d'action (ADR-001). « Noyau » désigne la forme canonique $\{A,C,D,E,K,R,\mathrm{dom}\}$ du contrat. Les distances sont à valeurs rationnelles, ce qui permet des vérifications exactes.

**Deux constats nouveaux** issus de cette rédaction, à lire en premier (détails aux sections 8.4 et 8.5) :

1. **Le domaine doit entrer dans la métrique.** Sans cela, deux intentions de domaines différents, donc d'identités différentes (D2), seraient à distance 0 : l'axiome M2 échoue. Une règle simple le corrige (ADR-009 proposé).
2. **Avec la métrique canonique, $\Omega_I$ est un espace discret** : chaque intention est isolée. Convergence, compacité et continuité deviennent triviales ; les notions utiles sont d'autres (ADR-010 proposé). Ce constat modifie la lecture des chapitres 9 à 14.

# Chapitre 6 — Les objets : intention, action, identité

## 6.1 Termes d'action

**Définition 6.1 (terme d'action).** L'ensemble $\mathcal T$ des termes d'action est le plus petit ensemble contenant

- les **atomes** $\mathrm{at}(v,\pi)$ où $v$ est un verbe (identifiant) et $\pi$ une fonction partielle finie de paramètres vers des scalaires ;
- les **composés** $\mathrm{seq}(t_1,\dots,t_n)$ et $\mathrm{par}(t_1,\dots,t_n)$ avec $n\ge 1$ et $t_i\in\mathcal T$.

L'ordre des arguments compte dans $\mathrm{seq}$ ; il ne compte pas dans $\mathrm{par}$ (multi-ensemble). *(Contrat : `CANONICAL.md` §3.)*

**Définition 6.2 (normalisation $\nu$).** $\nu:\mathcal T\to\mathcal T$ est définie par récurrence sur la structure.

- $\nu(\mathrm{at}(v,\pi))=\mathrm{at}(v,\pi)$.
- Pour $\mathrm{op}\in\{\mathrm{seq},\mathrm{par}\}$ : soit $s_i=\nu(t_i)$. On **aplatit** : on remplace chaque $s_i$ de la forme $\mathrm{op}(u_1,\dots,u_m)$ par la suite $u_1,\dots,u_m$. On obtient $(r_1,\dots,r_k)$.
  - Si $k=1$, $\nu(\mathrm{op}(t_1,\dots,t_n))=r_1$.
  - Sinon, pour $\mathrm{par}$, on **trie** les $r_j$ par octets de leur sérialisation canonique (doublons conservés) ; pour $\mathrm{seq}$, on garde l'ordre. Le résultat est $\mathrm{op}(r_1,\dots,r_k)$.

**Définition 6.3 (terme normal).** Un terme est *normal* s'il ne contient aucun composé à un seul argument, aucun composé dont un argument a le même opérateur que lui, et si tous ses $\mathrm{par}$ sont triés.

**Théorème 6.1 (forme normale, idempotence).** Pour tout $t\in\mathcal T$, $\nu(t)$ est normal et $\nu(\nu(t))=\nu(t)$. Si $t$ est déjà normal, $\nu(t)=t$. **[P]** **[V]** `test_contract.py::test_idempotence` (3000 documents), `test_seq_order_matters_par_order_does_not`.

*Démonstration.* Par récurrence structurelle. Pour un atome, c'est immédiat. Soit $t=\mathrm{op}(t_1,\dots,t_n)$ ; par hypothèse de récurrence chaque $s_i=\nu(t_i)$ est normal. Aucun $s_i$ n'est un composé à un argument. Après aplatissement, chaque $r_j$ est un argument d'un $s_i$ de même opérateur (donc normal, et d'opérateur différent de $\mathrm{op}$ puisque $s_i$ l'est), ou bien un $s_i$ d'opérateur différent ou un atome conservé tel quel. Aucun $r_j$ n'a donc l'opérateur $\mathrm{op}$. Si $k\ge 2$ le résultat a au moins deux arguments, aucun de même opérateur, et il est trié si c'est un $\mathrm{par}$ : il est normal. Si $k=1$, le résultat $r_1$ est normal. Pour l'idempotence : si $t$ est normal, ses arguments sont normaux donc fixés par $\nu$ (hypothèse de récurrence) ; l'aplatissement ne change rien (aucun argument de même opérateur) ; $k=n\ge 2$ ; le tri d'une liste déjà triée est neutre. Donc $\nu(t)=t$, et comme $\nu(t)$ est normal, $\nu(\nu(t))=\nu(t)$. $\square$

## 6.2 Intention, noyau, identité

**Définition 6.4 (intention structurellement valide).** Un document est une intention valide s'il satisfait le schéma `intention.schema.json` et les règles de `CANONICAL.md` (types, formats, entiers sûrs, chaînes NFC). L'ensemble de ces documents est noté $\mathcal D$. Les méta-données (`id`, `revision`, `priority`, `confidence`, `evidence`, `goal`, dates, auteur) en font partie mais **n'entrent pas dans l'identité** (ADR-002).

**Définition 6.5 (noyau).** $\kappa(I)=\{A=\nu(A),\ C,\ D,\ E,\ K,\ R,\ \mathrm{dom}\}$ où $D,E,K,R$ sont mis en forme canonique, triés et sans doublon.

**Définition 6.6 (identité).** $\mathrm{iid}(I)=\texttt{canon1:sha256:}\,\mathrm{SHA256}(\mathrm{JCS}(\kappa(I)))$, où JCS est la sérialisation RFC 8785.

**Définition 6.7 (équivalence).** $I\approx J$ ssi $\kappa(I)=\kappa(J)$. C'est une relation d'équivalence (noyau d'une application). L'ensemble des **intentions** est le quotient
$$\Omega_I=\mathcal D/{\approx}\ \simeq\ \kappa(\mathcal D)$$
(les classes sont représentées par leurs noyaux).

**Théorème 6.2 (identité).**

1. $I\approx J \Rightarrow \mathrm{iid}(I)=\mathrm{iid}(J)$. **[P]**
2. Modifier les méta-données ne change pas $\mathrm{iid}$ ; changer une valeur de $A,E,C,D,K,R$ ou du domaine, ou l'ordre d'un $\mathrm{seq}$, change $\kappa$ donc (sous 3) $\mathrm{iid}$. **[V]** `test_invariance` (3000), `test_sensitivity` (14 000).
3. $\mathrm{iid}(I)=\mathrm{iid}(J)\Rightarrow I\approx J$, **sous l'hypothèse de résistance aux collisions de SHA-256**. **[H]**

*Démonstration.* (1) $\mathrm{iid}$ est une fonction de $\kappa$. (2) $\kappa$ ne lit pas les méta-données ; l'injectivité de JCS sur les noyaux est donnée par la spécification (clés triées, entiers seuls, chaînes NFC). (3) Une égalité d'empreintes avec des noyaux distincts fournit une collision SHA-256. $\square$

**Remarque 6.1 (limite connue).** Les expressions de condition ne sont pas analysées : deux écritures d'une même condition donnent deux identités (ADR-002, `canon2`).

**Théorème 6.3 (dénombrabilité).** $\Omega_I$ est dénombrable. **[P]**

*Démonstration.* Chaque noyau est une chaîne JSON finie sur un alphabet dénombrable (UTF-8) ; l'ensemble des chaînes finies est dénombrable, et $\Omega_I\simeq\kappa(\mathcal D)$ s'y injecte. $\square$

*Conséquence.* Aucune « intention limite » non constructible n'existe dans $\Omega_I$ ; tout objet manipulé par IQL/IDB est une chaîne finie.

# Chapitre 7 — Espaces d'intentions

**Définition 7.1 ($\Omega_I$ et ses sous-espaces).** $\Omega_I$ est l'espace de la définition 6.7, imposé à l'écriture (ADR-008). Pour un domaine $\delta$, $\Omega_I[\delta]=\{I:\mathrm{dom}(I)=\delta\}$. L'espace **admissible** $\Omega_I^{\delta}\subseteq\Omega_I[\delta]$ est l'ensemble des intentions qui passent en plus les règles de domaine et l'intégrité référentielle (`CHECK`) ; ce statut est enregistré, non imposé à l'écriture. Un **sous-espace** est une partie de $\Omega_I$ définie par un prédicat sur le noyau (donc invariant par $\approx$).

**Proposition 7.1 (partition par domaine).** $\Omega_I=\bigsqcup_{\delta}\Omega_I[\delta]$ (union disjointe). **[P]** Le domaine fait partie du noyau (ADR-002) : chaque classe a un seul domaine.

**Proposition 7.2 (algèbre des sous-espaces).** Les sous-espaces, munis de $\cup,\cap,\setminus$ (opérations IQL `UNION`, `INTERSECT`, `EXCEPT`) et du complément dans $\Omega_I$, forment une **algèbre de Boole** (parties de $\Omega_I$ définies par prédicats, stable par combinaison booléenne de prédicats). **[P]** Les lois (commutativité, associativité, distributivité, De Morgan, absorption) sont celles des prédicats ; elles seront testées par propriétés en B6.

**Définition 7.2 (graphe de relations externes).** Les relations vers d'autres intentions (`intent:<id>`) ne font pas partie du noyau (ADR-002). Elles forment un graphe orienté $G=(\Omega_I,\to)$ porté par les identifiants logiques. La connexité (chap. 12) est celle de **$G$**, non celle d'une topologie.

# Chapitre 8 — La métrique canonique

## 8.1 Un théorème qui sert six fois

**Définition 8.1 (transformée de Steinhaus).** Soit $(X,d)$ un espace métrique et $a\in X$ une base. Posons $|x|=d(x,a)$ et
$$\delta_a(x,y)=\frac{2\,d(x,y)}{|x|+|y|+d(x,y)}\quad(\text{avec }\delta_a(a,a)=0).$$

**Théorème 8.1 (Steinhaus).** $\delta_a$ est une distance sur $X$, à valeurs dans $[0,1]$. **[P]** **[V]** `test_metric.py` (ensembles : $32^3$ triplets ; séquences : $40^3$ ; contextes : $27^3$, exacts).

*Démonstration.* *Symétrie, positivité, identité.* $\delta_a$ est symétrique et positive ; $\delta_a(x,y)=0$ ssi $d(x,y)=0$ ssi $x=y$ (si le dénominateur est nul, alors $x=y=a$). *Valeurs.* L'inégalité triangulaire avec $a$ donne $|x|+|y|\ge d(x,y)$, d'où $|x|+|y|+d(x,y)\ge 2d(x,y)$ et $\delta_a\le 1$.

*Inégalité triangulaire.* Soient $x,y,z$, $u=d(x,y)$, $v=d(y,z)$. Si $x=y$ ou $y=z$, l'inégalité est triviale. Sinon les trois dénominateurs ci-dessous sont strictement positifs (un dénominateur nul force $x=y=a$ ou $y=z=a$). Posons $S=|x|+|z|+u+v>0$.

1. La fonction $t\mapsto t/(c+t)$ est croissante. Comme $d(x,z)\le u+v$ :
$$\delta_a(x,z)=\frac{2d(x,z)}{|x|+|z|+d(x,z)}\le\frac{2(u+v)}{S}.$$
2. Par l'inégalité triangulaire avec la base, $|y|\le |z|+v$ et $|y|\le |x|+u$. Donc
$$|x|+|y|+u\le S\qquad\text{et}\qquad |y|+|z|+v\le S.$$
3. Il en résulte
$$\delta_a(x,y)+\delta_a(y,z)=\frac{2u}{|x|+|y|+u}+\frac{2v}{|y|+|z|+v}\ \ge\ \frac{2u}{S}+\frac{2v}{S}\ \ge\ \delta_a(x,z).\qquad\square$$

**Corollaire 8.2 (les cinq distances élémentaires).** **[P]**

1. $d_E,d_K,d_D,d_R$ : $X=$ ensembles finis, $d(X,Y)=|X\triangle Y|$, base $\emptyset$. Alors $\delta=|X\triangle Y|/|X\cup Y|$ : c'est la **distance de Jaccard** (avec $\delta(\emptyset,\emptyset)=0$). **[V]** égalité testée sur les 1024 couples de parties d'un univers à 5 éléments.
2. $d_A$ : $X=$ suites finies de jetons, $d=$ distance de Levenshtein, base la suite vide. Alors $\delta=2L/(|x|+|y|+L)$ : c'est la distance d'édition normalisée de **Yujian–Bo** avec coût unitaire.
3. $d_C$ : $X=$ fonctions partielles finies, $d(f,g)=$ nombre de clés où $f$ et $g$ diffèrent (une clé absente d'un côté compte comme différence), base la fonction vide. Alors $|f|$ est le nombre de clés de $f$, et $\delta=2h/(|f|+|g|+h)$.

*Précision sur ADR-003.* L'ADR-003 décrivait $d_C$ comme « Jaccard sur les clés combiné à une distance par clé ». La définition ci-dessus (3) est une formulation précise de cette idée qui garantit M1–M4 par le théorème 8.1 ; elle précise `metric/v1` (non encore gelé avant la porte G5).

**Jetons d'une action.** La sérialisation préfixe de $\nu(A)$ — un jeton par atome (son JSON canonique), un jeton $(\mathrm{op},n)$ par composé suivi des jetons de ses arguments — est **injective** (le nombre d'arguments est donné, donc la lecture est non ambiguë). **[P]** Deux actions normalisées sont égales ssi leurs suites de jetons sont égales.

## 8.2 La métrique canonique

**Définition 8.2 (métrique canonique `metric/v1`).** Soient des poids $w_A,w_E,w_C,w_D,w_K,w_R\ge 0{,}01$ de somme 1 (ADR-004 ; défaut $1/6$). Pour $I,J\in\Omega_I$ :
$$d(I,J)=\begin{cases}1&\text{si }\mathrm{dom}(I)\neq\mathrm{dom}(J),\\ w_A\,\delta_A+w_E\,\delta_E+w_C\,\delta_C+w_D\,\delta_D+w_K\,\delta_K+w_R\,\delta_R&\text{sinon.}\end{cases}$$

**Théorème 8.3 (axiomes M1–M4).** $d$ est une distance sur $\Omega_I$, à valeurs dans $[0,1]$. **[P]** **[V]** `test_canonical_metric_axioms_on_random_intentions` : 450 intentions, 100 000 triplets tirés au hasard, calculs exacts en rationnels ; $d(I,J)=0\iff\mathrm{iid}(I)=\mathrm{iid}(J)$.

*Démonstration.* *M1, M3.* Chaque $\delta\in[0,1]$ et $\sum w=1$ donnent $d\in[0,1]$ ; la symétrie est héritée.
*M2.* Si $\mathrm{dom}$ diffèrent, $d=1>0$. Sinon, $d=0$ ssi chaque $\delta_\bullet=0$ (poids $>0$) ssi chaque composante est égale ($\delta=0\iff$ égalité, théorème 8.1 ; pour $A$, jetons injectifs) ssi $\kappa(I)=\kappa(J)$.
*M4.* Soient $x,y,z$. Si les trois domaines sont égaux, $d$ est somme pondérée de distances : l'inégalité s'ajoute terme à terme. Si $\mathrm{dom}(x)\ne\mathrm{dom}(z)$, alors $d(x,z)=1$ et $y$ diffère de $x$ ou de $z$ par le domaine, donc $d(x,y)+d(y,z)\ge 1$. Si $\mathrm{dom}(x)=\mathrm{dom}(z)\ne\mathrm{dom}(y)$, alors $d(x,y)+d(y,z)=2\ge d(x,z)$. $\square$

**Proposition 8.4 (poids positifs indispensables).** Si l'un des poids est nul, $d$ n'est qu'une **pseudo-métrique** : deux intentions qui ne diffèrent que par la composante de poids nul sont à distance 0 sans être égales. **[P]** (immédiat). **[V]** `test_weights_floor_is_enforced`. *Cela corrige le Théorème 8.5.1 du Tome I (« positifs ou nuls » devient « strictement positifs »).*

## 8.3 Le domaine dans la métrique

**Proposition 8.5 (nécessité).** Si la définition 8.2 ignorait le domaine, deux intentions de même contenu dans deux domaines (identités distinctes, D2) seraient à distance 0 : M2 sur $\Omega_I$ échouerait. **[V]** `test_domain_must_be_part_of_the_metric`.

*Décision proposée (ADR-009).* La distance entre domaines différents vaut 1 ; à l'intérieur d'un domaine, somme pondérée. Cette règle est celle de la définition 8.2.

## 8.4 Topologie : un espace discret

**Théorème 8.6 (isolement).** Pour tout $x\in\Omega_I$, il existe $\rho(x)>0$ tel que $B(x,\rho(x))=\{x\}$. On peut prendre
$$\rho(x)=\frac{w_{\min}}{1+s(x)},\qquad s(x)=\max\{|A_x|,|E_x|,|C_x|,|D_x|,|K_x|,|R_x|\},$$
où $|A_x|$ est la longueur de la suite de jetons de $x$ et les autres sont les cardinaux. **[P]** **[V]** `test_every_point_is_isolated_but_space_is_not_uniformly_discrete` (toutes les paires d'un lot de 450 intentions).

*Démonstration.* Soit $y\ne x$. Si les domaines diffèrent, $d(x,y)=1\ge\rho(x)$. Sinon une composante diffère, disons la $i$-ième, de distance de base $h\ge 1$ (cardinal de la différence symétrique, distance d'édition ou nombre de clés différentes). Dans les trois cas, $h\ge 1$ et $|y_i|\le|x_i|+h$ (pour les ensembles et le contexte, la différence couvre l'excédent ; pour les suites, $L\ge\big||y|-|x|\big|$). Alors
$$\delta_i=\frac{2h}{|x_i|+|y_i|+h}\ \ge\ \frac{2h}{2|x_i|+2h}=\frac{h}{|x_i|+h}\ \ge\ \frac1{|x_i|+1}\ \ge\ \frac1{1+s(x)}.$$
(La dernière minoration : $h/(c+h)$ est croissante en $h$, minimale en $h=1$.) Donc $d(x,y)\ge w_i\,\delta_i\ge w_{\min}/(1+s(x))$. $\square$

**Corollaire 8.7 (conséquences).** Pour la topologie métrique de $(\Omega_I,d)$ : **[P]**

1. **Tout singleton est ouvert** : la topologie est discrète.
2. **Les suites convergentes sont stationnaires** : $x_n\to x$ implique $x_n=x$ à partir d'un rang.
3. **Les suites de Cauchy sont stationnaires** ; donc $(\Omega_I,d)$ est **complet**. (Pour $\varepsilon<\rho(x_N)$, tous les $x_n$, $n\ge N$, sont égaux à $x_N$.)
4. **Les compacts sont les parties finies.**
5. **Toute fonction** $\Omega_I\to Y$ (métrique) est continue au sens $\varepsilon$–$\delta$.
6. $(\Omega_I,d)$ n'est **ni uniformément discret** (les distances entre points distincts ne sont pas minorées : $\delta(\{1..n\},\{1..n{+}1\})=1/(n{+}1)\to 0$ **[V]**) **ni précompact** (il existe une infinité de points à distance $\ge w_{\min}$, par exemple des intentions sans entité commune).

## 8.5 Ce que cela change pour la théorie

Le constat 8.4 ne remet pas en cause la métrique (elle est correcte et utile) mais **la lecture topologique** annoncée au Tome I :

| Notion du Tome I | Avec `metric/v1` | Notion utile à la place |
|---|---|---|
| Convergence d'une suite d'intentions | Équivaut à la **stationnarité** | **Stabilisation** : une suite de révisions $(I_n)$ qui devient constante ; ou monotonie de $q$ bornée (D5) |
| Complétude | Vraie, sans contenu | Cohérence : tout raffinement repasse la validation structurelle (ADR-008) |
| Compacité | $\Leftrightarrow$ finitude | Bornes de taille d'un sous-espace ; pagination |
| Continuité $\varepsilon$–$\delta$ | Toujours vraie | **Fonctions lipschitziennes** : $|f(I)-f(J)|\le L\,d(I,J)$ ; **rayon et plus proches voisins** (`WITHIN`, `NEAREST`) |
| Connexité topologique | Aucune (discret) | Connexité du **graphe** $G$ des relations externes (définition 7.2) |

*Décision proposée (ADR-010).* La « topologie » reste celle de D6, mais le livre et le code retiennent les notions de la colonne de droite. Les théorèmes des chapitres 9 à 14 sont à reformuler en conséquence (phase B9).

# Annexe A — Traçabilité : énoncé → vérification

| Énoncé | Statut | Vérification |
|----------------------|--------|------------------------------------------------------------|
| Déf. 6.2, Th. 6.1 (forme normale, idempotence) | [P] [V] | `canon1/tests/test_contract.py` : `test_idempotence`, `test_seq_order_matters_par_order_does_not` ; vecteurs `seq_*`, `par_*` |
| Th. 6.2 (identité : invariance, sensibilité) | [P] [V] [H] | `test_invariance`, `test_sensitivity`, `test_hash_matches_coreutils`, 44 vecteurs, différentiel Python/JS |
| Th. 6.3 (dénombrable) | [P] | — |
| Prop. 7.1, 7.2 (partition, algèbre de Boole) | [P] | lois testées par propriétés en B6 |
| Th. 8.1, Cor. 8.2 (Steinhaus, distances élémentaires) | [P] [V] | `metric1/tests/test_metric.py` : `test_steinhaus_sets_is_jaccard_and_metric`, `test_sequences_metric`, `test_contexts_metric` |
| Th. 8.3 (M1–M4 sur $\Omega_I$) | [P] [V] | `test_canonical_metric_axioms_on_random_intentions` |
| Prop. 8.4 (poids $>0$) | [P] [V] | `test_weights_floor_is_enforced` |
| Prop. 8.5 (domaine dans la métrique) | [V] | `test_domain_must_be_part_of_the_metric` |
| Th. 8.6, Cor. 8.7 (isolement, discrétion) | [P] [V] | `test_every_point_is_isolated_but_space_is_not_uniformly_discrete` |

# Annexe B — Corrections à reporter dans le Tome I

1. **Th. 8.5.1** : poids « positifs ou nuls » $\to$ **strictement positifs** (Prop. 8.4).
2. **Chap. 8** : ajouter le traitement du **domaine** (Prop. 8.5, ADR-009 proposé).
3. **Chap. 6** : l'identité est définie sur le **noyau** (Déf. 6.5–6.7) ; les méta-données (`priority`, `confidence`, …) n'en font pas partie (ADR-002).
4. **Chap. 9 à 14** : reformuler convergence, complétude, compacité et continuité selon la table de la section 8.5 (ADR-010 proposé).
5. **ADR-003** : préciser $d_C$ comme transformée de Steinhaus de la distance de Hamming (Cor. 8.2).

# Annexe C — Limites de cette version

- Les preuves sont écrites pour le noyau tel que défini par `canon1` ; l'ajout d'opérateurs d'action (choix, boucle) ou d'une forme canonique des conditions (`canon2`) exigera de les reprendre.
- Les vérifications numériques sont des **contre-exemples potentiels** : elles ne remplacent pas les preuves, qui sont écrites, mais détectent les erreurs d'énoncé.
- L'identité repose sur la résistance aux collisions de SHA-256 (hypothèse **[H]**).
- Les chapitres 9 à 14 (fonctions, suites, algèbre) ne sont pas encore révisés (phase B9).
