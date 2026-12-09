import shutil, copy, json, os, random, subprocess, sys, tempfile, unittest, hashlib
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..")
sys.path.insert(0, os.path.join(ROOT, "reference"))
import canon

VECTORS = json.load(open(os.path.join(ROOT, "vectors", "vectors.json"), encoding="utf-8"))["vectors"]
SCHEMA = json.load(open(os.path.join(ROOT, "intention.schema.json"), encoding="utf-8"))

VERBS = ["commander", "verifier", "notifier", "archiver", "inscrire", "payer"]
WORDS = ["a", "b", "café", "café", "\U0001F48A", "深", "x y", "t\tz", "q\"r", "\\"]

def rand_scalar(r):
    return r.choice([None, True, False, r.randint(-10**6, 10**6), r.choice(WORDS), 9007199254740991])

def rand_action(r, depth=0):
    if depth > 2 or r.random() < 0.5:
        return {"verb": r.choice(VERBS), "params": {f"p{i}": rand_scalar(r) for i in range(r.randint(0, 2))}}
    return {"op": r.choice(["seq", "par"]), "args": [rand_action(r, depth + 1) for _ in range(r.randint(1, 3))]}

def rand_doc(r):
    return {
        "domain": r.choice(["ecole", "pharmacie", "eglise"]),
        "A": rand_action(r),
        "E": [{"role": f"r{r.randint(0, 3)}", "ref": f"entity:e{r.randint(0, 5)}"} for _ in range(r.randint(0, 4))],
        "C": {f"k{i}": rand_scalar(r) for i in range(r.randint(0, 3))},
        "D": [{"kind": r.choice(sorted(canon.KINDS)), "severity": r.choice(["hard", "soft"]),
               "expr": r.choice(WORDS) + r.choice(["", " "])} for _ in range(r.randint(0, 3))],
        "K": [f"fact:f{r.randint(0, 5)}" for _ in range(r.randint(0, 3))],
        "R": [{"type": f"t{r.randint(0, 2)}", "from": r.choice(["A", "E[r0]", "C"]), "to": r.choice(["D", "K", "E[r1]"])}
              for _ in range(r.randint(0, 2))],
    }

def to_document(core):
    d = dict(core); d["domain"] = d.pop("dom"); return d

class Contract(unittest.TestCase):
    def test_vectors_python(self):
        for v in VECTORS:
            try:
                d = canon.parse_strict(v["input_json"])
                got = {"valid": True, "canonical": canon.canonical(d), "iid": canon.iid(d)}
            except canon.CanonError as e:
                got = {"valid": False, "error": e.code}
            self.assertEqual(got, v["expect"], v["name"])

    def test_vector_relations(self):
        by = {v["name"]: v for v in VECTORS}
        for v in VECTORS:
            if v["same_iid_as"]:
                self.assertEqual(v["expect"]["iid"], by[v["same_iid_as"]]["expect"]["iid"], v["name"])
            if v["differs_from"]:
                self.assertNotEqual(v["expect"]["iid"], by[v["differs_from"]]["expect"]["iid"], v["name"])

    def test_hash_matches_coreutils(self):
        v = next(x for x in VECTORS if x["name"] == "pharmacie_complet")["expect"]
        if shutil.which("sha256sum"):  # absent sous Windows : on se rabat sur hashlib
            out = subprocess.run(["sha256sum"], input=v["canonical"].encode("utf-8"), capture_output=True, check=True).stdout.split()[0].decode()
        else:
            out = hashlib.sha256(v["canonical"].encode("utf-8")).hexdigest()
        self.assertEqual(v["iid"], "canon1:sha256:" + out)
        self.assertEqual(out, hashlib.sha256(v["canonical"].encode()).hexdigest())

    def test_idempotence(self):
        r = random.Random(1)
        for _ in range(3000):
            d = rand_doc(r)
            core = canon.normalize(d)
            again = canon.normalize(to_document(core))
            self.assertEqual(core, again)
            self.assertEqual(canon.canonical(d), canon.canonical(to_document(core)))

    def test_invariance(self):
        r = random.Random(2)
        for _ in range(3000):
            d = rand_doc(r)
            base = canon.iid(d)
            e = copy.deepcopy(d)
            for k in ("E", "D", "K", "R"):
                r.shuffle(e[k])
            e.update(id="x-1", revision=r.randint(1, 99), meta={"priority": r.randint(0, 100), "n": 1.5})
            self.assertEqual(base, canon.iid(e))

    def test_sensitivity(self):
        r = random.Random(3)
        changed = 0
        for _ in range(2000):
            d = rand_doc(r)
            base = canon.iid(d)
            for mut in (
                lambda x: x.update(domain="autre"),
                lambda x: x["C"].update(nouvelle_cle=1),
                lambda x: x["E"].append({"role": "zz", "ref": "entity:zz"}),
                lambda x: x["D"].append({"kind": "custom", "severity": "hard", "expr": "unique-condition"}),
                lambda x: x["K"].append("fact:zz-unique"),
                lambda x: x["R"].append({"type": "tz", "from": "A", "to": "K"}),
                lambda x: x.update(A={"op": "seq", "args": [x["A"], {"verb": "ajoute"}]}),
            ):
                e = copy.deepcopy(d); mut(e)
                self.assertNotEqual(base, canon.iid(e)); changed += 1
        self.assertEqual(changed, 2000 * 7)

    def test_seq_order_matters_par_order_does_not(self):
        a, b = {"verb": "commander"}, {"verb": "verifier"}
        base = {"domain": "d", "E": [], "C": {}, "D": [], "K": [], "R": []}
        self.assertNotEqual(canon.iid({**base, "A": {"op": "seq", "args": [a, b]}}), canon.iid({**base, "A": {"op": "seq", "args": [b, a]}}))
        self.assertEqual(canon.iid({**base, "A": {"op": "par", "args": [a, b]}}), canon.iid({**base, "A": {"op": "par", "args": [b, a]}}))

    def test_valid_vectors_satisfy_json_schema(self):
        try:
            import jsonschema
        except ImportError:
            self.skipTest("jsonschema not installed")
        for v in VECTORS:
            if v["expect"]["valid"]:
                jsonschema.validate(json.loads(v["input_json"]), SCHEMA)

    def test_differential_python_vs_javascript(self):
        r = random.Random(4)
        texts = [json.dumps(rand_doc(r), ensure_ascii=False) for _ in range(3000)]
        texts += [v["input_json"] for v in VECTORS]
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False, encoding="utf-8") as f:
            json.dump(texts, f, ensure_ascii=False); name = f.name
        try:
            out = subprocess.run(["node", os.path.join(HERE, "diff_batch.js"), name], capture_output=True, check=True).stdout
        finally:
            os.unlink(name)
        js = json.loads(out)
        self.assertEqual(len(js), len(texts))
        for text, got in zip(texts, js):
            try:
                d = canon.parse_strict(text)
                want = {"valid": True, "canonical": canon.canonical(d), "iid": canon.iid(d)}
            except canon.CanonError as e:
                want = {"valid": False, "error": e.code}
            self.assertEqual(got, want, text[:200])

if __name__ == "__main__":
    unittest.main(verbosity=2)
