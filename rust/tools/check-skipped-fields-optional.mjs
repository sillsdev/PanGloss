// Fails when a field of a schema type is written with skip_serializing_if but has no serde(default):
// schemars then lists it as required, yet the wire leaves it out when empty. Option fields are never required
// unless they also override their schema with schemars(schema_with = ...).
import fs from 'node:fs';
import path from 'node:path';

const root = process.argv[2];
const bad = [];
const walk = (dir) => {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) {
      if (e.name !== 'target' && e.name !== 'node_modules') walk(p);
    } else if (p.endsWith('.rs')) scan(p);
  }
};
const scan = (p) => {
  const L = fs.readFileSync(p, 'utf8').split('\n');
  for (let i = 0; i < L.length; i++) {
    if (!/^\s*#\[serde\(/.test(L[i])) continue;
    let attr = L[i];
    let j = i;
    while (!attr.includes(')]') && j + 1 < L.length) attr += L[++j];
    if (!attr.includes('skip_serializing_if') || /flatten/.test(attr) || /(\(|,\s*)default\b/.test(attr)) continue;
    let k = j + 1;
    let fieldAttrs = attr;
    while (k < L.length && !/^\s*(pub(\([a-z]+\))?\s+)?\w+\s*:/.test(L[k])) fieldAttrs += ' ' + L[k++];
    for (let p = i - 1; p >= 0 && /^\s*(#\[|\/\/\/)/.test(L[p]); p--) fieldAttrs += ' ' + L[p];
    if (/:\s*Option</.test(L[k]) && !/schema_with/.test(fieldAttrs)) continue;
    let s = i;
    while (s > 0 && !/\b(struct|enum)\s/.test(L[s])) s--;
    let schema = false;
    for (let t = s; t > 0 && t > s - 8; t--) {
      if (/JsonSchema/.test(L[t])) schema = true;
      if (t < s && /^\s*(}|\{|$)/.test(L[t])) break;
    }
    if (schema) bad.push(`${p}:${i + 1}: ${L[k].trim()}`);
  }
};
walk(root);
if (bad.length) {
  console.error('skip_serializing_if without serde(default) on a schema field (the schema marks it required):');
  console.error(bad.join('\n'));
  process.exit(1);
}
