// Independent implementation of the IQL intention contract v1 (canon1), written
// from CANONICAL.md. Node >= 20, no dependencies.
'use strict';
const crypto = require('node:crypto');

class CanonError extends Error { constructor(code, msg = '') { super(`${code}: ${msg}`); this.code = code; } }
const fail = (code, msg) => { throw new CanonError(code, msg); };

const MAX_INT = Number.MAX_SAFE_INTEGER; // 2^53 - 1
const ID = /^[a-z][a-z0-9_]{0,63}$/;
const TAIL = '[A-Za-z0-9_.\\-/]{1,128}';
const ENTITY = new RegExp(`^entity:${TAIL}$`);
const FACT = new RegExp(`^fact:${TAIL}$`);
const SLOT = /^(A|C|D|E|K)(\[[a-z0-9_]+\])?$/;
const KINDS = new Set(['deadline', 'budget', 'exclusion', 'permission', 'invariant', 'custom']);
const SEVS = new Set(['hard', 'soft']);
const TOP = new Set(['id', 'revision', 'meta', 'domain', 'A', 'E', 'C', 'D', 'K', 'R']);
const REQUIRED = ['domain', 'A', 'E', 'C', 'D', 'K', 'R'];

const isObj = (x) => x !== null && typeof x === 'object' && !Array.isArray(x);

// A numeric literal with '.', 'e' or 'E' (even `1.0`) or an integer beyond 2^53-1 is turned into a
// marker so validation can refuse it in identity-bearing components while `meta` stays free.
class FloatToken { constructor(text) { this.text = text; } }
class RangeToken { constructor(text) { this.text = text; } }
function parseStrict(text) {
  return JSON.parse(text, (key, value, context) => {
    if (typeof value === 'number' && context && typeof context.source === 'string') {
      if (/[.eE]/.test(context.source)) return new FloatToken(context.source);
      if (!Number.isSafeInteger(value)) return new RangeToken(context.source);
    }
    return value;
  });
}

function nfc(s) {
  if (typeof s !== 'string') fail('E_STRING', 'not a string');
  if (!s.isWellFormed()) fail('E_STRING', 'lone surrogate');
  if (s.includes('\u0000')) fail('E_STRING', 'NUL');
  return s.normalize('NFC');
}
const ident = (v) => (typeof v === 'string' && ID.test(v) ? v : fail('E_ID', String(v)));
const refOf = (v, re) => (typeof v === 'string' && re.test(v) ? v : fail('E_REF', String(v)));
function scalar(v) {
  if (v === null || typeof v === 'boolean') return v;
  if (v instanceof FloatToken) fail('E_FLOAT', v.text);
  if (v instanceof RangeToken) fail('E_RANGE', v.text);
  if (typeof v === 'number') {
    if (!Number.isInteger(v)) fail('E_FLOAT', String(v));
    if (Math.abs(v) > MAX_INT) fail('E_RANGE', String(v));
    return v === 0 ? 0 : v; // normalize -0
  }
  if (typeof v === 'string') return nfc(v);
  return fail('E_SCALAR', JSON.stringify(v));
}
function exactKeys(o, keys) {
  if (!isObj(o)) fail('E_STRUCT', 'object expected');
  const got = Object.keys(o).sort().join();
  if (got !== [...keys].sort().join()) fail('E_STRUCT', got);
}

// JCS (RFC 8785) for the value subset used here. Keys are ASCII identifiers.
function jcs(o) {
  if (o === null) return 'null';
  if (typeof o === 'boolean') return o ? 'true' : 'false';
  if (typeof o === 'number') return String(o);
  if (typeof o === 'string') return JSON.stringify(o);
  if (Array.isArray(o)) return '[' + o.map(jcs).join(',') + ']';
  const keys = Object.keys(o).sort((a, b) => Buffer.compare(Buffer.from(a, 'utf16le').swap16(), Buffer.from(b, 'utf16le').swap16()));
  return '{' + keys.map((k) => JSON.stringify(k) + ':' + jcs(o[k])).join(',') + '}';
}
const bytes = (s) => Buffer.from(s, 'utf8');
const byBytes = (a, b) => Buffer.compare(bytes(a), bytes(b));

function canonSet(items) {
  const m = new Map();
  for (const it of items) m.set(jcs(it), it);
  return [...m.keys()].sort(byBytes).map((k) => m.get(k));
}

function canonAction(a) {
  if (!isObj(a)) fail('E_ACTION', 'object expected');
  if ('verb' in a) {
    if (!Object.keys(a).every((k) => k === 'verb' || k === 'params')) fail('E_ACTION', 'atom keys');
    const params = a.params === undefined ? {} : a.params;
    if (!isObj(params)) fail('E_ACTION', 'params');
    const out = {};
    for (const [k, v] of Object.entries(params)) out[ident(k)] = scalar(v);
    return { params: out, verb: ident(a.verb) };
  }
  if ((a.op === 'seq' || a.op === 'par') && Object.keys(a).length === 2 && 'args' in a) {
    if (!Array.isArray(a.args) || a.args.length === 0) fail('E_ACTION', 'empty args');
    let flat = [];
    for (const child of a.args.map(canonAction)) {
      if (child.op === a.op) flat = flat.concat(child.args); else flat.push(child);
    }
    if (a.op === 'par') flat.sort((x, y) => byBytes(jcs(x), jcs(y)));
    return flat.length === 1 ? flat[0] : { args: flat, op: a.op };
  }
  return fail('E_ACTION', 'neither atom nor seq/par');
}

function normalize(doc) {
  if (!isObj(doc)) fail('E_STRUCT', 'document must be an object');
  for (const k of Object.keys(doc)) if (!TOP.has(k)) fail('E_STRUCT', `unknown key ${k}`);
  for (const k of REQUIRED) if (!(k in doc)) fail('E_MISSING', k);
  if ('id' in doc && (typeof doc.id !== 'string' || doc.id === '')) fail('E_STRUCT', 'id');
  if ('revision' in doc) {
    if (!Number.isInteger(doc.revision)) fail('E_STRUCT', 'revision');
    if (doc.revision < 1) fail('E_RANGE', 'revision');
  }
  if ('meta' in doc && !isObj(doc.meta)) fail('E_STRUCT', 'meta');

  const dom = ident(doc.domain);
  const A = canonAction(doc.A);
  if (!Array.isArray(doc.E)) fail('E_STRUCT', 'E');
  const E = doc.E.map((e) => { exactKeys(e, ['role', 'ref']); return { ref: refOf(e.ref, ENTITY), role: ident(e.role) }; });
  if (!isObj(doc.C)) fail('E_STRUCT', 'C');
  const C = {};
  for (const [k, v] of Object.entries(doc.C)) C[ident(k)] = scalar(v);
  if (!Array.isArray(doc.D)) fail('E_STRUCT', 'D');
  const D = doc.D.map((d) => {
    exactKeys(d, ['kind', 'severity', 'expr']);
    if (!KINDS.has(d.kind) || !SEVS.has(d.severity)) fail('E_ENUM', 'kind/severity');
    const expr = nfc(d.expr).replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, '');
    if (expr.length < 1 || [...expr].length > 1000) fail('E_EXPR', 'length');
    return { expr, kind: d.kind, severity: d.severity };
  });
  if (!Array.isArray(doc.K)) fail('E_STRUCT', 'K');
  const K = doc.K.map((k) => refOf(k, FACT));
  if (!Array.isArray(doc.R)) fail('E_STRUCT', 'R');
  const R = doc.R.map((r) => {
    exactKeys(r, ['type', 'from', 'to']);
    for (const s of [r.from, r.to]) if (typeof s !== 'string' || !SLOT.test(s)) fail('E_REF', String(s));
    return { from: r.from, to: r.to, type: ident(r.type) };
  });
  return { A, C, D: canonSet(D), E: canonSet(E), K: canonSet(K), R: canonSet(R), dom };
}

const canonical = (doc) => jcs(normalize(doc));
const iid = (doc) => 'canon1:sha256:' + crypto.createHash('sha256').update(bytes(canonical(doc))).digest('hex');

module.exports = { CanonError, parseStrict, normalize, canonical, iid };
