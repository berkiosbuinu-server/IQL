"""Generate vectors/vectors.json with the Python reference implementation.
Inputs are stored as raw JSON text so that every implementation parses the same bytes."""
import json, sys, os
sys.path.insert(0, os.path.dirname(__file__))
import canon

BASE = {"domain": "pharmacie",
        "A": {"verb": "commander", "params": {"quantite": 200}},
        "E": [{"role": "produit", "ref": "entity:medicament-12"}, {"role": "fournisseur", "ref": "entity:four-3"}],
        "C": {"acteur": "pharmacien_2", "urgence": True},
        "D": [{"kind": "deadline", "severity": "hard", "expr": "maintenant <= '2026-12-09T18:00'"}],
        "K": ["fact:f-884"],
        "R": [{"type": "applies_to", "from": "A", "to": "E[produit]"}]}

def v(**over):
    d = json.loads(json.dumps(BASE)); d.update(over); return d

vectors = []
def add(name, text, note="", same_as=None, differs_from=None):
    vectors.append({"name": name, "input_json": text, "note": note, "same_iid_as": same_as, "differs_from": differs_from})
def addobj(name, obj, **kw):
    add(name, json.dumps(obj, ensure_ascii=False), **kw)

minimal = {"domain": "ecole", "A": {"verb": "inscrire"}, "E": [], "C": {}, "D": [], "K": [], "R": []}
addobj("minimal", minimal, note="empty sets; params omitted in input, present in output")
addobj("pharmacie_complet", v())
addobj("meta_change_same_iid", dict(v(), id="int-001", revision=7, meta={"priority": 85, "confidence": "0.80", "evidence": [{"source": "message"}]}),
       note="id, revision, meta are outside identity", same_as="pharmacie_complet")
add("meta_float_allowed", json.dumps(dict(BASE, meta={"priority": 85, "confidence": 0.8, "ratio": 1.0, "big": 1e300}), ensure_ascii=False).replace('"ratio": 1.0', '"ratio": 1.0'),
    note="floating-point literals are allowed inside meta only", same_as="pharmacie_complet")
addobj("E_order_permuted", v(E=list(reversed(BASE["E"]))), same_as="pharmacie_complet")
addobj("E_duplicate_collapsed", v(E=BASE["E"] + [BASE["E"][0]]), same_as="pharmacie_complet")
addobj("K_set_order", v(K=["fact:f-9", "fact:f-1"]), note="K sorted by canonical bytes")
addobj("K_set_order_permuted", v(K=["fact:f-1", "fact:f-9"]), same_as="K_set_order")
addobj("D_differs", v(D=[{"kind": "deadline", "severity": "soft", "expr": "maintenant <= '2026-12-09T18:00'"}]),
       note="the Condition contributes to identity", differs_from="pharmacie_complet")
addobj("D_expr_edge_whitespace", v(D=[{"kind": "deadline", "severity": "hard", "expr": "  maintenant <= '2026-12-09T18:00'\n"}]), same_as="pharmacie_complet")
addobj("domain_differs", v(domain="ecole"), differs_from="pharmacie_complet")
addobj("R_internal_removed", v(R=[]), note="removing an internal relation changes identity", differs_from="pharmacie_complet")
seqab = {"op": "seq", "args": [{"verb": "verifier"}, {"verb": "commander"}]}
seqba = {"op": "seq", "args": [{"verb": "commander"}, {"verb": "verifier"}]}
addobj("seq_ab", v(A=seqab))
addobj("seq_ba_order_matters", v(A=seqba), differs_from="seq_ab")
addobj("seq_nested_flattened", v(A={"op": "seq", "args": [{"op": "seq", "args": [{"verb": "verifier"}]}, {"verb": "commander"}]}), same_as="seq_ab")
par1 = {"op": "par", "args": [{"verb": "notifier"}, {"verb": "archiver"}]}
par2 = {"op": "par", "args": [{"verb": "archiver"}, {"verb": "notifier"}]}
addobj("par_order_1", v(A=par1))
addobj("par_order_2", v(A=par2), same_as="par_order_1")
addobj("par_single_arg_is_atom", v(A={"op": "par", "args": [{"verb": "commander", "params": {"quantite": 200}}]}), same_as="pharmacie_complet")
addobj("par_duplicates_kept", v(A={"op": "par", "args": [{"verb": "notifier"}, {"verb": "notifier"}]}), note="par is a multiset")
addobj("nfc_composed", v(C={"nom": "café"}))
addobj("nfc_decomposed", v(C={"nom": "café"}), same_as="nfc_composed", note="NFC normalization")
addobj("unicode_astral_and_cjk", v(C={"nom": "\U0001F48A 深圳"}), note="non-BMP and CJK written as raw UTF-8")
addobj("control_chars_escaped", v(C={"note": "a\tb\u001fc\u007fd"}), note="tab -> \\t, U+001F -> \\u001f, DEL not escaped")
addobj("int_boundary_ok", v(C={"n": 9007199254740991, "m": -9007199254740991, "z": 0}))
addobj("null_and_bool", v(C={"a": None, "b": False, "c": True}))
addobj("decimal_as_string", v(C={"prix": "0.80"}), note="decimals are strings")

# invalid vectors (exactly one defect each)
inv = lambda name, text, code: add(name, text, note="expect " + code)
def with_C(frag):  # raw text so we control number syntax
    return '{"domain":"d","A":{"verb":"x"},"E":[],"C":%s,"D":[],"K":[],"R":[]}' % frag
inv("bad_float_1_5", with_C('{"p":1.5}'), "E_FLOAT")
inv("bad_float_1_0", with_C('{"p":1.0}'), "E_FLOAT")
inv("bad_float_exponent", with_C('{"p":1e2}'), "E_FLOAT")
inv("bad_int_range", with_C('{"p":9007199254740992}'), "E_RANGE")
inv("bad_scalar_array", with_C('{"p":[1]}'), "E_SCALAR")
inv("bad_id_uppercase", with_C('{"Prix":1}'), "E_ID")
inv("bad_string_lone_surrogate", with_C('{"p":"\\ud800"}'), "E_STRING")
inv("bad_string_nul", with_C('{"p":"a\\u0000b"}'), "E_STRING")
for name, mod, code in [
    ("bad_E_ref_prefix", lambda d: d.update(E=[{"role": "produit", "ref": "fact:x"}]), "E_REF"),
    ("bad_K_ref_prefix", lambda d: d.update(K=["entity:x"]), "E_REF"),
    ("bad_R_slot", lambda d: d.update(R=[{"type": "t", "from": "Z", "to": "A"}]), "E_REF"),
    ("bad_missing_A", lambda d: d.pop("A"), "E_MISSING"),
    ("bad_unknown_top_key", lambda d: d.update(extra=1), "E_STRUCT"),
    ("bad_seq_empty_args", lambda d: d.update(A={"op": "seq", "args": []}), "E_ACTION"),
    ("bad_action_shape", lambda d: d.update(A={"verbe": "x"}), "E_ACTION"),
    ("bad_severity", lambda d: d.update(D=[{"kind": "deadline", "severity": "maybe", "expr": "x"}]), "E_ENUM"),
    ("bad_expr_blank", lambda d: d.update(D=[{"kind": "deadline", "severity": "hard", "expr": "   "}]), "E_EXPR"),
    ("bad_revision_zero", lambda d: d.update(revision=0), "E_RANGE"),
]:
    d = json.loads(json.dumps(BASE)); mod(d); inv(name, json.dumps(d), code)

# compute expectations with the reference implementation
for vec in vectors:
    try:
        doc = canon.parse_strict(vec["input_json"])
        vec["expect"] = {"valid": True, "canonical": canon.canonical(doc), "iid": canon.iid(doc)}
    except canon.CanonError as e:
        vec["expect"] = {"valid": False, "error": e.code}

# sanity: the generator's own notes must agree with the computed results
names = {x["name"]: x for x in vectors}
for vec in vectors:
    n = vec["note"]
    if n.startswith("expect "):
        assert vec["expect"] == {"valid": False, "error": n[7:]}, (vec["name"], vec["expect"])
    if vec["same_iid_as"]:
        assert vec["expect"]["iid"] == names[vec["same_iid_as"]]["expect"]["iid"], vec["name"]
    if vec["differs_from"]:
        assert vec["expect"]["iid"] != names[vec["differs_from"]]["expect"]["iid"], vec["name"]

out = os.path.join(os.path.dirname(__file__), "..", "vectors", "vectors.json")
json.dump({"contract": "canon1", "count": len(vectors), "vectors": vectors}, open(out, "w", encoding="utf-8"), ensure_ascii=False, indent=1)
print(len(vectors), "vectors;", sum(1 for x in vectors if x["expect"]["valid"]), "valid,", sum(1 for x in vectors if not x["expect"]["valid"]), "invalid")
