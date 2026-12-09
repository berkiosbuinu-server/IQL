"""metric/v1 : métrique canonique sur les intentions (référence).

Toutes les distances élémentaires sont des transformées de Steinhaus
    delta(x, y) = 2 d(x, y) / (|x| + |y| + d(x, y))      (0 si x = y = base)
d'une distance de base d, avec |x| = d(x, base).
  - ensembles (E, K, D, R) : d = |XΔY|, base = ∅  -> distance de Jaccard
  - action A               : d = Levenshtein sur les jetons, base = séquence vide
  - contexte C             : d = Hamming sur les fonctions prolongées par ⊥, base = fonction vide
La métrique canonique : 1 si les domaines diffèrent, sinon somme pondérée (poids > 0, somme 1).
"""
import json, os, sys
from fractions import Fraction

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "..", "canon1", "reference"))
import canon  # noqa: E402

COMPONENTS = ("A", "E", "C", "D", "K", "R")
DEFAULT_WEIGHTS = {k: Fraction(1, 6) for k in COMPONENTS}
WEIGHT_FLOOR = Fraction(1, 100)


def steinhaus(d, size_x, size_y):
    """Transformée de Steinhaus à partir de d(x,y) et des tailles d(x,base), d(y,base)."""
    den = size_x + size_y + d
    return Fraction(0) if den == 0 else Fraction(2 * d, den)


def jaccard(X, Y):
    X, Y = set(X), set(Y)
    return steinhaus(len(X ^ Y), len(X), len(Y))


def levenshtein(a, b):
    prev = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        cur = [i]
        for j, y in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (x != y)))
        prev = cur
    return prev[-1]


def d_seq(a, b):
    return steinhaus(levenshtein(a, b), len(a), len(b))


def d_ctx(c1, c2):
    """c1, c2 : dict clé -> valeur (comparaison typée)."""
    h = sum(1 for k in set(c1) | set(c2) if k not in c1 or k not in c2 or c1[k] != c2[k])
    return steinhaus(h, len(c1), len(c2))


def _j(x):
    return json.dumps(x, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def tokens(term):
    """Sérialisation préfixe du terme d'action canonique : injective."""
    if "verb" in term:
        return [("a", _j(term))]
    out = [(term["op"], str(len(term["args"])))]
    for a in term["args"]:
        out += tokens(a)
    return out


def parts(core):
    """Composantes d'un noyau canonique sous la forme utilisée par les distances."""
    return {
        "A": tokens(core["A"]),
        "E": {_j(x) for x in core["E"]},
        "C": {k: _j(v) for k, v in core["C"].items()},
        "D": {_j(x) for x in core["D"]},
        "K": {_j(x) for x in core["K"]},
        "R": {_j(x) for x in core["R"]},
        "dom": core["dom"],
    }


def check_weights(w):
    assert set(w) == set(COMPONENTS), "six poids exigés"
    assert all(v >= WEIGHT_FLOOR for v in w.values()), "poids >= plancher 0,01 (ADR-004)"
    assert sum(w.values()) == 1, "somme des poids = 1"


def distance(p, q, weights=DEFAULT_WEIGHTS):
    """p, q : sorties de parts()."""
    if p["dom"] != q["dom"]:
        return Fraction(1)
    return (weights["A"] * d_seq(p["A"], q["A"])
            + weights["E"] * jaccard(p["E"], q["E"])
            + weights["C"] * d_ctx(p["C"], q["C"])
            + weights["D"] * jaccard(p["D"], q["D"])
            + weights["K"] * jaccard(p["K"], q["K"])
            + weights["R"] * jaccard(p["R"], q["R"]))


def size(p):
    """Taille maximale des composantes (sert au rayon d'isolement)."""
    return max(len(p["A"]), len(p["E"]), len(p["C"]), len(p["D"]), len(p["K"]), len(p["R"]))


def isolation_radius(p, weights=DEFAULT_WEIGHTS):
    """Rayon r(x) > 0 tel que B(x, r) = {x} : min(w) / (1 + taille max)."""
    return min(weights.values()) / (1 + size(p))
