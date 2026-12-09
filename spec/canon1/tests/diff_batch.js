// Reads a JSON array of raw document strings, prints canonical + iid (or error) per line as JSON.
'use strict';
const fs = require('node:fs');
const canon = require('../reference/canon.js');
const inputs = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const out = inputs.map((text) => {
  try { const d = canon.parseStrict(text); return { valid: true, canonical: canon.canonical(d), iid: canon.iid(d) }; }
  catch (e) { if (!(e instanceof canon.CanonError)) throw e; return { valid: false, error: e.code }; }
});
process.stdout.write(JSON.stringify(out));
