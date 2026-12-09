"""Reference implementation of the IQL intention contract v1 (canon1).

Usage as a library: normalize(doc) -> core dict, canonical(doc) -> str, iid(doc) -> str.
All errors are CanonError with a stable `code` (see CANONICAL.md, section 7).
"""
import hashlib
import json
import re
import unicodedata

MAX_INT = 2**53 - 1
ID_RE = re.compile(r"^[a-z][a-z0-9_]{0,63}$")
REF_TAIL = r"[A-Za-z0-9_.\-/]{1,128}"
ENTITY_RE = re.compile(r"^entity:" + REF_TAIL + r"$")
FACT_RE = re.compile(r"^fact:" + REF_TAIL + r"$")
SLOT_RE = re.compile(r"^(A|C|D|E|K)(\[[a-z0-9_]+\])?$")
KINDS = {"deadline", "budget", "exclusion", "permission", "invariant", "custom"}
SEVERITIES = {"hard", "soft"}
TOP_KEYS = {"id", "revision", "meta", "domain", "A", "E", "C", "D", "K", "R"}
REQUIRED = ("domain", "A", "E", "C", "D", "K", "R")
EDGE_WS = " \t\n\r"


class CanonError(Exception):
    def __init__(self, code, message=""):
        super().__init__(f"{code}: {message}")
        self.code = code


class FloatToken:
    """A numeric literal with '.', 'e' or 'E'. Allowed inside `meta`, refused elsewhere (E_FLOAT)."""
    def __init__(self, text):
        self.text = text


def parse_strict(text):
    """Parse JSON text. Non-integer numeric literals become FloatToken (even `1.0`), so that
    validation can refuse them in identity-bearing components while `meta` stays free."""
    return json.loads(text, parse_float=FloatToken)


def nfc(s):
    if not isinstance(s, str):
        raise CanonError("E_STRING", "not a string")
    try:
        s.encode("utf-8")
    except UnicodeEncodeError:
        raise CanonError("E_STRING", "lone surrogate")
    if "\x00" in s:
        raise CanonError("E_STRING", "NUL")
    return unicodedata.normalize("NFC", s)


def ident(v):
    if not isinstance(v, str) or not ID_RE.match(v):
        raise CanonError("E_ID", repr(v))
    return v


def ref(v, pattern):
    if not isinstance(v, str) or not pattern.match(v):
        raise CanonError("E_REF", repr(v))
    return v


def scalar(v):
    if isinstance(v, bool) or v is None:
        return v
    if isinstance(v, (float, FloatToken)):
        raise CanonError("E_FLOAT", "non-integer literal")
    if isinstance(v, int):
        if abs(v) > MAX_INT:
            raise CanonError("E_RANGE", str(v))
        return v
    if isinstance(v, str):
        return nfc(v)
    raise CanonError("E_SCALAR", repr(v))


def exact_keys(obj, keys, code="E_STRUCT"):
    if not isinstance(obj, dict):
        raise CanonError(code, "object expected")
    if set(obj) != set(keys):
        raise CanonError(code, f"keys {sorted(obj)} != {sorted(keys)}")


def jstr(s):
    return json.dumps(s, ensure_ascii=False)


def jcs(o):
    if o is None:
        return "null"
    if o is True:
        return "true"
    if o is False:
        return "false"
    if isinstance(o, int):
        return str(o)
    if isinstance(o, str):
        return jstr(o)
    if isinstance(o, list):
        return "[" + ",".join(jcs(x) for x in o) + "]"
    if isinstance(o, dict):
        keys = sorted(o, key=lambda k: k.encode("utf-16-be"))
        return "{" + ",".join(jstr(k) + ":" + jcs(o[k]) for k in keys) + "}"
    raise CanonError("E_SCALAR", repr(o))


def canon_set(items):
    pairs = {}
    for it in items:
        pairs[jcs(it)] = it
    return [pairs[k] for k in sorted(pairs, key=lambda s: s.encode("utf-8"))]


def canon_action(a):
    if not isinstance(a, dict):
        raise CanonError("E_ACTION", "object expected")
    if "verb" in a:
        if not set(a) <= {"verb", "params"}:
            raise CanonError("E_ACTION", "atom keys")
        params = a.get("params", {})
        if not isinstance(params, dict):
            raise CanonError("E_ACTION", "params")
        return {"params": {ident(k): scalar(v) for k, v in params.items()}, "verb": ident(a["verb"])}
    if a.get("op") in ("seq", "par") and set(a) == {"op", "args"}:
        op, args = a["op"], a["args"]
        if not isinstance(args, list) or not args:
            raise CanonError("E_ACTION", "empty args")
        flat = []
        for child in (canon_action(x) for x in args):
            if child.get("op") == op:
                flat.extend(child["args"])
            else:
                flat.append(child)
        if op == "par":
            flat.sort(key=lambda x: jcs(x).encode("utf-8"))
        return flat[0] if len(flat) == 1 else {"args": flat, "op": op}
    raise CanonError("E_ACTION", "neither atom nor seq/par")


def normalize(doc):
    if not isinstance(doc, dict):
        raise CanonError("E_STRUCT", "document must be an object")
    if not set(doc) <= TOP_KEYS:
        raise CanonError("E_STRUCT", f"unknown keys {sorted(set(doc) - TOP_KEYS)}")
    for k in REQUIRED:
        if k not in doc:
            raise CanonError("E_MISSING", k)
    if "id" in doc and (not isinstance(doc["id"], str) or not doc["id"]):
        raise CanonError("E_STRUCT", "id")
    if "revision" in doc:
        r = doc["revision"]
        if isinstance(r, bool) or not isinstance(r, int):
            raise CanonError("E_STRUCT", "revision")
        if r < 1:
            raise CanonError("E_RANGE", "revision")
    if "meta" in doc and not isinstance(doc["meta"], dict):
        raise CanonError("E_STRUCT", "meta")

    dom = ident(doc["domain"])
    A = canon_action(doc["A"])

    if not isinstance(doc["E"], list):
        raise CanonError("E_STRUCT", "E")
    E = []
    for e in doc["E"]:
        exact_keys(e, ("role", "ref"))
        E.append({"ref": ref(e["ref"], ENTITY_RE), "role": ident(e["role"])})

    if not isinstance(doc["C"], dict):
        raise CanonError("E_STRUCT", "C")
    C = {ident(k): scalar(v) for k, v in doc["C"].items()}

    if not isinstance(doc["D"], list):
        raise CanonError("E_STRUCT", "D")
    D = []
    for d in doc["D"]:
        exact_keys(d, ("kind", "severity", "expr"))
        if d["kind"] not in KINDS or d["severity"] not in SEVERITIES:
            raise CanonError("E_ENUM", "kind/severity")
        expr = nfc(d["expr"]).strip(EDGE_WS)
        if not 1 <= len(expr) <= 1000:
            raise CanonError("E_EXPR", "length")
        D.append({"expr": expr, "kind": d["kind"], "severity": d["severity"]})

    if not isinstance(doc["K"], list):
        raise CanonError("E_STRUCT", "K")
    K = [ref(k, FACT_RE) for k in doc["K"]]

    if not isinstance(doc["R"], list):
        raise CanonError("E_STRUCT", "R")
    R = []
    for r in doc["R"]:
        exact_keys(r, ("type", "from", "to"))
        for slot in (r["from"], r["to"]):
            if not isinstance(slot, str) or not SLOT_RE.match(slot):
                raise CanonError("E_REF", repr(slot))
        R.append({"from": r["from"], "to": r["to"], "type": ident(r["type"])})

    return {"A": A, "C": C, "D": canon_set(D), "E": canon_set(E), "K": canon_set(K),
            "R": canon_set(R), "dom": dom}


def canonical(doc):
    return jcs(normalize(doc))


def iid(doc):
    return "canon1:sha256:" + hashlib.sha256(canonical(doc).encode("utf-8")).hexdigest()
