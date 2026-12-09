import itertools, json, os, random, sys, unittest
from fractions import Fraction

HERE = os.path.dirname(__file__)
sys.path.insert(0, os.path.join(HERE, "..", "reference"))
sys.path.insert(0, os.path.join(HERE, "..", "..", "canon1", "tests"))
sys.path.insert(0, os.path.join(HERE, "..", "..", "canon1", "reference"))
import canon, metric  # noqa: E402
import test_contract as tc  # noqa: E402  (générateur rand_doc)


def assert_metric(tc_, pts, dist, label):
    n = 0
    for x, y in itertools.product(pts, repeat=2):
        dxy = dist(x, y)
        tc_.assertEqual(dxy == 0, x == y, f"{label}: M2")
        tc_.assertEqual(dxy, dist(y, x), f"{label}: M3")
        tc_.assertGreaterEqual(dxy, 0, f"{label}: M1")
    for x, y, z in itertools.product(pts, repeat=3):
        tc_.assertLessEqual(dist(x, z), dist(x, y) + dist(y, z), f"{label}: M4")
        n += 1
    return n


class Metric(unittest.TestCase):
    def test_steinhaus_sets_is_jaccard_and_metric(self):
        U = range(5)
        pts = [frozenset(c) for r in range(6) for c in itertools.combinations(U, r)]
        for x, y in itertools.product(pts, repeat=2):
            union = x | y
            expect = Fraction(0) if not union else Fraction(len(x ^ y), len(union))
            self.assertEqual(metric.jaccard(x, y), expect)
        self.assertEqual(assert_metric(self, pts, metric.jaccard, "ensembles"), 32 ** 3)

    def test_sequences_metric(self):
        pts = [tuple(w) for r in range(4) for w in itertools.product("abc", repeat=r)]
        self.assertEqual(len(pts), 40)
        self.assertEqual(assert_metric(self, pts, metric.d_seq, "séquences"), 40 ** 3)

    def test_contexts_metric(self):
        vals = [None, "a", "b"]
        pts = []
        for combo in itertools.product(vals, repeat=3):
            pts.append({k: v for k, v in zip("xyz", combo) if v is not None})
        key = lambda c: json.dumps(c, sort_keys=True)
        seen = {}
        for c in pts:
            seen[key(c)] = c
        pts = [json.loads(k) for k in seen]
        self.assertEqual(len(pts), 27)
        d = lambda a, b: metric.d_ctx(a, b)
        # égalité structurelle de dict
        for x, y in itertools.product(pts, repeat=2):
            self.assertEqual(d(x, y) == 0, x == y)
            self.assertEqual(d(x, y), d(y, x))
        for x, y, z in itertools.product(pts, repeat=3):
            self.assertLessEqual(d(x, z), d(x, y) + d(y, z))

    def _pool(self, n=300, seed=7):
        r = random.Random(seed)
        pool = []
        for _ in range(n):
            doc = tc.rand_doc(r)
            core = canon.normalize(doc)
            pool.append((canon.iid(doc), metric.parts(core), doc))
        # variantes proches : même document, un seul champ modifié
        for i in range(n // 2):
            base = pool[i][2]
            import copy
            v = copy.deepcopy(base)
            v["C"]["cle_extra"] = r.choice([1, "x", True])
            pool.append((canon.iid(v), metric.parts(canon.normalize(v)), v))
        return pool

    def test_canonical_metric_axioms_on_random_intentions(self):
        pool = self._pool()
        r = random.Random(11)
        memo = {}

        def dist(i, j):
            k = (i, j)
            if k not in memo:
                memo[k] = metric.distance(pool[i][1], pool[j][1])
            return memo[k]

        N = len(pool)
        for _ in range(100_000):
            i, j, k = r.randrange(N), r.randrange(N), r.randrange(N)
            dij, djk, dik = dist(i, j), dist(j, k), dist(i, k)
            self.assertGreaterEqual(dij, 0)
            self.assertLessEqual(dij, 1)
            self.assertEqual(dij, dist(j, i))                                   # M3
            self.assertEqual(dij == 0, pool[i][0] == pool[j][0], "M2 sur Ω_I")  # M2 = même iid
            self.assertLessEqual(dik, dij + djk)                                # M4

    def test_domain_must_be_part_of_the_metric(self):
        r = random.Random(5)
        doc = tc.rand_doc(r)
        other = dict(doc, domain="autre_domaine" if doc["domain"] != "autre_domaine" else "ailleurs")
        self.assertNotEqual(canon.iid(doc), canon.iid(other))
        p, q = metric.parts(canon.normalize(doc)), metric.parts(canon.normalize(other))
        self.assertEqual(metric.distance(p, q), 1)
        # sans traitement du domaine, la distance serait 0 : M2 échouerait
        p2, q2 = dict(p, dom="x"), dict(q, dom="x")
        self.assertEqual(metric.distance(p2, q2), 0)

    def test_every_point_is_isolated_but_space_is_not_uniformly_discrete(self):
        pool = self._pool()
        for a in pool:
            rho = metric.isolation_radius(a[1])
            for b in pool:
                if a[0] != b[0]:
                    self.assertGreaterEqual(metric.distance(a[1], b[1]), rho)
        # pas uniformément discret : des points distincts arbitrairement proches
        def chain(n):
            return {f"fact:f{i}" for i in range(n)}
        prev = None
        for n in (10, 100, 1000):
            d = metric.jaccard(chain(n), chain(n + 1))
            self.assertEqual(d, Fraction(1, n + 1))
            self.assertLess(d, prev if prev else 1)
            prev = d

    def test_weights_floor_is_enforced(self):
        metric.check_weights(metric.DEFAULT_WEIGHTS)
        bad = dict(metric.DEFAULT_WEIGHTS, A=Fraction(0), E=Fraction(1, 3))
        with self.assertRaises(AssertionError):
            metric.check_weights(bad)


if __name__ == "__main__":
    unittest.main()
