#!/usr/bin/env python3
"""End-to-end check of a running idb-server (IQLP/1, Python-v8.1 operations). Standard library only.

    python tools/parity_check.py --port 7400 --token <admin-token-from-server.json>

Run it against a THROWAWAY database: it creates intents named parity-*, a token named parity-reader,
then deletes/revokes them. Exit code 0 = every check passed.
"""
import argparse, json, socket, ssl, sys


class Remote(Exception):
    def __init__(self, code, message):
        super().__init__(f"{code}: {message}")
        self.code = code


def make_call(host, port, tls):
    counter = [0]

    def call(op, payload=None, token=None):
        counter[0] += 1
        rid = f"parity-{counter[0]}"
        msg = {"protocol": "IQLP/1", "type": "request", "request_id": rid, "operation": op,
               "payload": payload or {}, "auth": {"bearer": token}}
        raw = socket.create_connection((host, port), timeout=10)
        if tls:
            raw = ssl.create_default_context().wrap_socket(raw, server_hostname=host)
        with raw:
            raw.sendall(json.dumps(msg).encode() + b"\n")
            data = b""
            while not data.endswith(b"\n"):
                chunk = raw.recv(65536)
                if not chunk:
                    break
                data += chunk
        reply = json.loads(data)
        if reply.get("request_id") != rid:
            raise AssertionError(f"request_id mismatch: {reply}")
        if not reply["ok"]:
            raise Remote(reply["error"]["code"], reply["error"]["message"])
        return reply["result"]

    return call


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=7400)
    ap.add_argument("--token", required=True, help="admin token declared in the server manifest")
    ap.add_argument("--tls", action="store_true")
    args = ap.parse_args()
    call = make_call(args.host, args.port, args.tls)
    admin = args.token
    failures = []

    def check(name, fn):
        try:
            fn()
            print(f"ok    {name}")
        except Exception as exc:  # noqa: BLE001
            failures.append(name)
            print(f"FAIL  {name}: {exc!r}")

    def expect(code, op, payload=None, token=admin):
        try:
            call(op, payload, token)
        except Remote as exc:
            assert exc.code == code, f"expected {code}, got {exc.code} ({exc})"
            return
        raise AssertionError(f"expected {code}, call succeeded")

    def intent(i, prio):
        return {"id": f"parity-{i}", "domain": "parity", "target": "T", "goal": f"goal {i}", "priority": prio}

    def hello():
        r = call("protocol.hello", token=admin)
        assert r["protocol"] == "IQLP/1" and "intent.query" in r["operations"], r

    def crud():
        assert call("intent.create", {"intent": intent("a", 90)}, admin)["revision"] == 1
        call("intent.create", {"intent": intent("b", 40)}, admin)
        expect("CONFLICT", "intent.create", {"intent": intent("a", 1)})
        expect("INVALID_ARGUMENT", "intent.create", {"intent": intent("c", 101)})
        assert call("intent.get", {"intent_id": "parity-a"}, admin)["goal"] == "goal a"
        expect("NOT_FOUND", "intent.get", {"intent_id": "parity-zzz"})
        changed = dict(intent("a", 95), goal="changed")
        up = call("intent.update", {"intent": changed, "expected_revision": 1}, admin)
        assert up["revision"] == 2 and up["goal"] == "changed", up
        expect("CONFLICT", "intent.update", {"intent": changed, "expected_revision": 1})
        lst = call("intent.list", {"domain": "parity"}, admin)
        assert lst["total"] == 2 and lst["intents"][0]["id"] == "parity-a", lst

    def relations_and_iql():
        rel = {"source_id": "parity-a", "relation_type": "DEPENDS_ON", "target_id": "parity-b", "weight": 0.5}
        call("relation.create", rel, admin)
        expect("CONFLICT", "relation.create", rel)
        expect("INVALID_ARGUMENT", "relation.create", dict(rel, target_id="parity-missing"))
        assert len(call("relation.list", {"intent_id": "parity-b"}, admin)["relations"]) == 1
        q = call("intent.query", {"statement": "FIND INTENTS WHERE id = 'parity-a' FOLLOW RELATION DEPENDS_ON"}, admin)
        assert [x["id"] for x in q["roots"]] == ["parity-a"] and [x["id"] for x in q["related"]] == ["parity-b"], q
        assert call("intent.query", {"statement": "FIND INTENTS WHERE DOMAIN = 'parity' ORDER BY priority ASC LIMIT 1"}, admin)["roots"][0]["id"] == "parity-b"
        expect("INVALID_ARGUMENT", "intent.query", {"statement": "SELECT 1"})
        assert call("intent.explain", {"intent_id": "parity-a"}, admin)["explanation"]["outgoing"]

    def status_and_integrity():
        assert call("runtime.status", token=admin)["counts"]["intents"] >= 2
        assert call("idb.integrity", token=admin)["ok"] is True

    def scopes():
        secret = call("token.create", {"name": "parity-reader", "scope": "read"}, admin)["token"]
        assert call("intent.get", {"intent_id": "parity-a"}, secret)["id"] == "parity-a"
        expect("FORBIDDEN", "intent.create", {"intent": intent("r", 1)}, token=secret)
        expect("FORBIDDEN", "token.list", token=secret)
        call("token.revoke", {"name": "parity-reader"}, admin)
        expect("UNAUTHENTICATED", "intent.get", {"intent_id": "parity-a"}, token=secret)
        expect("UNAUTHENTICATED", "intent.get", {"intent_id": "parity-a"}, token="not-a-token")
        expect("UNKNOWN_OPERATION", "nope.op")

    def cleanup():
        call("intent.delete", {"intent_id": "parity-b"}, admin)  # also removes its relations
        assert call("relation.list", {"intent_id": "parity-a"}, admin)["relations"] == []
        call("intent.delete", {"intent_id": "parity-a"}, admin)
        assert call("idb.integrity", token=admin)["ok"] is True

    for name, fn in [("protocol.hello", hello), ("intent CRUD + revisions", crud),
                     ("relations + IQL query", relations_and_iql), ("status + integrity", status_and_integrity),
                     ("token scopes + revocation", scopes), ("delete cascade", cleanup)]:
        check(name, fn)
    print("\nALL PASSED" if not failures else f"\n{len(failures)} FAILED: {failures}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
