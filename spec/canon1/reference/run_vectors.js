// Replays vectors/vectors.json with the independent JavaScript implementation.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const canon = require('./canon.js');

const file = path.join(__dirname, '..', 'vectors', 'vectors.json');
const { vectors } = JSON.parse(fs.readFileSync(file, 'utf8'));
let bad = 0;
for (const v of vectors) {
  let got;
  try {
    const doc = canon.parseStrict(v.input_json);
    got = { valid: true, canonical: canon.canonical(doc), iid: canon.iid(doc) };
  } catch (e) {
    if (!(e instanceof canon.CanonError)) throw e;
    got = { valid: false, error: e.code };
  }
  if (JSON.stringify(got) !== JSON.stringify(v.expect)) {
    bad++;
    console.log('MISMATCH', v.name, '\n  expected', JSON.stringify(v.expect), '\n  got     ', JSON.stringify(got));
  }
}
console.log(`${vectors.length - bad}/${vectors.length} vectors identical (JavaScript vs Python reference)`);
process.exit(bad ? 1 : 0);
