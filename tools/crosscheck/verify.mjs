// Verifies every receipt of a JSON lines dump (tools/crosscheck.sh) at level signed with the
// JavaScript library @datumesh/verify, checks its receipt hash, and checks that the manifest
// given for each slice entry among its inputs is one the library accepts with that entry. A list by value
// (`where`, SPEC 15.13, provisional) is newer than the library: see verify.py.
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { verify, keysFromResponse, sliceEntry } from '@datumesh/verify';

const pkg = createRequire(import.meta.url)('@datumesh/verify/package.json');
const seen = new Set();
let manifests = 0;
let byValue = 0;
const sorted = (v) => (v && typeof v === 'object' && !Array.isArray(v)
  ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, sorted(v[k])])) : v);
const lines = readFileSync(process.argv[2], 'utf8').split('\n').filter((l) => l.length > 0);
lines.forEach((line, i) => {
  const o = JSON.parse(line);
  if (seen.has(o.hash)) return;
  seen.add(o.hash);
  const keys = Object.keys(o.keys).sort().map((host) => keysFromResponse(host, 200, o.keys[host]));
  const r = verify(o.receipt, keys);
  if (!(r.ok && r.level === 'signed' && r.hash === o.hash)) {
    console.log(`line ${i + 1}: ok=${r.ok} code=${r.code} level=${r.level} hash=${r.hash} want ${o.hash}: ${r.detail}`);
    process.exit(1);
  }
  const entries = JSON.parse(o.receipt).inputs.filter((e) => e.startsWith('slice:')).sort();
  const given = Object.keys(o.manifests || {}).sort();
  if (JSON.stringify(entries) !== JSON.stringify(given)) {
    console.log(`line ${i + 1}: the manifests given are not those of the slice entries`);
    process.exit(1);
  }
  for (const [entry, text] of Object.entries(o.manifests || {})) {
    const m = JSON.parse(text);
    if (Object.keys(m.slice).sort().join() === 'cell,value') {
      let code = 'taken';
      try { sliceEntry(m); } catch (e) { code = e.code; }
      const id = createHash('sha256').update(JSON.stringify(sorted(m.slice))).digest('hex');
      const members = sliceEntry({ members: m.members, slice: m.slice.cell }).split(':').pop();
      if (code !== 'E_SCHEMA' || `slice:${id}:${members}` !== entry) {
        console.log(`line ${i + 1}: list by value ${entry}: ${code}, slice:${id}:${members}`);
        process.exit(1);
      }
      byValue += 1;
      continue;
    }
    const got = sliceEntry(m);
    if (got !== entry) {
      console.log(`line ${i + 1}: manifest of ${entry} gives entry ${got}`);
      process.exit(1);
    }
    manifests += 1;
  }
});
console.log(`javascript @datumesh/verify ${pkg.version}: ${seen.size} receipts verified at signed, ${manifests} slice-entry manifests checked, ${byValue} lists by value refused as they must be`);
