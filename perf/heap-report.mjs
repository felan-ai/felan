import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const add = (map, key, value) => map.set(key, (map.get(key) ?? 0) + value);

function packageName(url) {
  if (!url || url.startsWith('node:')) return 'node internals and builtins';
  const nm = url.lastIndexOf('/node_modules/');
  if (nm >= 0) {
    const parts = url.slice(nm + '/node_modules/'.length).split('/');
    const typebox = url.match(/\.pnpm\/typebox@([^/]+)\//);
    return typebox ? `typebox@${typebox[1]}` : parts[0].startsWith('@') ? `${parts[0]}/${parts[1]}` : parts[0];
  }
  const repo = url.match(/(?:\/felan\/|<repo>\/)((?:apps|packages)\/[^/]+)\//);
  return repo ? `<repo>/${repo[1]}` : 'other';
}

function frameName(frame) {
  if (!frame) return '(no script frame)';
  const file = frame.url.replace(/^.*\/node_modules\//, '').replace(/^.*\/felan\//, '<repo>/');
  return `${frame.functionName || '(anon)'} ${file}:${frame.lineNumber + 1}`;
}

export function groupAllocations(profile) {
  if (!profile?.head?.callFrame) throw new Error('Expected a sampling heap profile with a head node');
  const packages = new Map(); const functions = new Map();
  let total = 0;
  const pending = [{ node: profile.head, script: undefined, user: undefined, owner: undefined }];
  while (pending.length) {
    const { node, script: outerScript, user: outerUser, owner: outerOwner } = pending.pop();
    const frame = node.callFrame;
    if (!frame) throw new Error('Heap profile node is missing a call frame');
    const script = frame.url ? frame : outerScript;
    const user = frame.url && !frame.url.startsWith('node:') ? frame : outerUser;
    const owner = /node:internal\/modules\//.test(frame.url) ? 'loader'
      : frame.url && !frame.url.startsWith('node:') ? 'user' : outerOwner;
    const size = node.selfSize ?? 0;
    if (!Number.isFinite(size) || size < 0) throw new Error('Invalid heap profile selfSize');
    if (size) {
      total += size;
      add(packages, owner === 'loader' ? '(module loader)' : packageName(user?.url), size);
      add(functions, frameName(script), size);
    }
    for (const child of node.children ?? []) pending.push({ node: child, script, user, owner });
  }
  return { total, packages, functions };
}

function show(title, rows) {
  console.log(`\n${title}`);
  for (const [name, bytes] of [...rows].sort((a, b) => b[1] - a[1])) {
    console.log(`${String(bytes).padStart(12)} bytes  ${name}`);
  }
}

function main() {
  const [file, ...extra] = process.argv.slice(2);
  if (!file || extra.length) throw new Error('Usage: node perf/heap-report.mjs <profile.heapprofile>');
  const input = JSON.parse(readFileSync(file, 'utf8'));
  const result = groupAllocations(input.daemon?.profile ?? input);
  console.log(`Sampled live allocations: ${result.total} bytes. Values are estimates, not total heap usage.`);
  show('Live allocations by allocating package', result.packages);
  show('Live allocations by allocating function', result.functions);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { main(); } catch (error) { console.error(error.message); process.exitCode = 1; }
}
