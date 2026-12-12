import assert from 'node:assert/strict';
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';

const [out, target] = process.argv.slice(2);
const registry = join(process.env.CARGO_HOME, 'registry/src');
const indexes = readdirSync(registry).map((name) => join(registry, name));
const dependencies = new Map();
for (const line of readFileSync(0, 'utf8').trimEnd().split('\n')) {
  const match = /^(\S+) v(\S+)(?: \(proc-macro\))?\|(.+?)(?: \(\*\))?$/.exec(line);
  if (!match) continue;
  const [, name, version, license] = match;
  assert.match(`${name}-${version}`, /^[A-Za-z0-9._+-]+$/);
  if (target?.includes('-linux-')) {
    assert(!['native-tls', 'openssl', 'openssl-sys', 'aws-lc-rs', 'aws-lc-sys', 'webpki-roots', 'webpki-root-certs'].includes(name),
      `Unexpected Linux TLS dependency: ${name}`);
  }
  dependencies.set(`${name}-${version}`, license);
}
assert(dependencies.size > 0, 'No third-party Cargo packages found.');
mkdirSync(out, { recursive: true });
const rows = [];
for (const [pkg, license] of [...dependencies].sort()) {
  const source = indexes.map((index) => join(index, pkg)).find(existsSync);
  assert(source, `No registry source for ${pkg}`);
  const notices = readdirSync(source, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && /^(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT|UNLICENSE|PATENTS)(?:[._-]|$)/i.test(entry.name))
    .map((entry) => relative(source, join(entry.parentPath, entry.name))).sort();
  for (const file of notices) {
    const dest = join(out, pkg, file);
    mkdirSync(dirname(dest), { recursive: true });
    copyFileSync(join(source, file), dest);
  }
  rows.push(`${pkg}\t${license}\t${notices.join(', ') || 'No standalone text found'}`);
}
writeFileSync(join(out, 'manifest.tsv'), `Package\tCargo license\tFiles\n${rows.join('\n')}\n`);
console.log(`Collected license notices for ${rows.length - rows.filter((row) => row.endsWith('No standalone text found')).length}/${rows.length} Cargo packages.`);
