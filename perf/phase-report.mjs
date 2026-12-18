import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const add = (map, key, value) => map.set(key, (map.get(key) ?? 0) + value);

function packageName(url) {
  const nm = url.lastIndexOf('/node_modules/');
  if (nm >= 0) {
    const parts = url.slice(nm + '/node_modules/'.length).split('/');
    return parts[0].startsWith('@') ? `${parts[0]}/${parts[1]}` : parts[0];
  }
  const repo = url.match(/(?:\/felan\/|<repo>\/)((?:apps|packages)\/[^/]+)\//);
  return repo ? `<repo>/${repo[1]}` : 'other';
}

function frameName(frame) {
  const file = frame.url.replace(/^.*\/node_modules\//, '').replace(/^.*\/felan\//, '<repo>/');
  return `${frame.functionName || '(anon)'} ${file}:${frame.lineNumber + 1}`;
}

export function groupPhases(profile, windowMs = Infinity) {
  if (!profile || !Array.isArray(profile.nodes) || !Array.isArray(profile.samples) ||
      !Array.isArray(profile.timeDeltas) || profile.samples.length !== profile.timeDeltas.length) {
    throw new Error('Expected a CPU profile with nodes, samples, and matching timeDeltas');
  }
  if (!(windowMs >= 0)) throw new Error('Window must be a non-negative number of milliseconds');
  const nodes = new Map(profile.nodes.map(node => [node.id, node]));
  const parents = new Map();
  for (const node of profile.nodes) for (const child of node.children ?? []) parents.set(child, node.id);
  const categories = new Map(['module resolve/read/link', 'module compile', 'module top-level evaluation',
    'daemon runtime work', 'garbage collection', 'node internals (no user frame)'].map(name => [name, 0]));
  const packages = new Map(); const runtime = new Map();
  let elapsed = 0; let busy = 0; let idle = 0;
  for (let i = 0; i < profile.samples.length && elapsed < windowMs; i++) {
    const interval = profile.timeDeltas[i] / 1000;
    if (!Number.isFinite(interval) || interval < 0) throw new Error('Invalid CPU profile time delta');
    const delta = Math.min(interval, windowMs - elapsed);
    elapsed += interval;
    const stack = []; const seen = new Set();
    for (let id = profile.samples[i]; id !== undefined; id = parents.get(id)) {
      if (seen.has(id)) throw new Error(`Cycle in CPU profile at node ${id}`);
      seen.add(id);
      const node = nodes.get(id);
      if (!node?.callFrame) throw new Error(`Missing CPU profile node ${id}`);
      stack.push(node.callFrame);
    }
    const leaf = stack[0];
    if (leaf.functionName === '(idle)') { idle += delta; continue; }
    busy += delta;
    const has = re => stack.some(frame => re.test(frame.functionName) || re.test(frame.url));
    if (leaf.functionName === '(garbage collector)') { add(categories, 'garbage collection', delta); continue; }
    if (has(/^compileSourceTextModule$|^wrapSafe$|compileFunctionForCJSLoader/)) {
      add(categories, 'module compile', delta); continue;
    }
    const isUser = frame => frame.url.startsWith('file:') || /^<repo>\/(apps|packages)\//.test(frame.url);
    const topLevel = stack.find(frame => isUser(frame) && frame.functionName === '' && frame.lineNumber <= 0);
    const user = stack.find(isUser);
    const loader = stack.find(frame => /node:internal\/modules\//.test(frame.url));
    if (loader && (!user || stack.indexOf(loader) < stack.indexOf(user))) {
      add(categories, 'module resolve/read/link', delta); continue;
    }
    if (topLevel && (topLevel === user || !has(/startDaemonService|runDaemonProcess/))) {
      add(categories, 'module top-level evaluation', delta);
      add(packages, packageName(topLevel.url), delta); continue;
    }
    if (!user) { add(categories, 'node internals (no user frame)', delta); continue; }
    add(categories, 'daemon runtime work', delta);
    const repo = stack.filter(frame => /(?:\/felan\/|<repo>\/)(apps|packages)\//.test(frame.url));
    add(runtime, frameName(repo.at(-2) ?? repo.at(-1) ?? user), delta);
  }
  return { categories, packages, runtime, busy, idle, elapsed: Math.min(elapsed, windowMs) };
}

function show(title, rows) {
  console.log(`\n${title}`);
  for (const [name, time] of [...rows].sort((a, b) => b[1] - a[1])) {
    console.log(`${time.toFixed(1).padStart(8)} ms  ${name}`);
  }
}

function main() {
  const [file, windowArg, ...extra] = process.argv.slice(2);
  if (!file || extra.length || (windowArg !== undefined && (!windowArg.trim() || !Number.isFinite(Number(windowArg))))) {
    throw new Error('Usage: node perf/phase-report.mjs <profile.cpuprofile> [window-ms]');
  }
  const input = JSON.parse(readFileSync(file, 'utf8'));
  const result = groupPhases(input.daemon?.profile ?? input, windowArg === undefined ? Infinity : Number(windowArg));
  console.log(`window 0..${result.elapsed.toFixed(1)} ms from profile start; busy ${result.busy.toFixed(1)} ms, idle ${result.idle.toFixed(1)} ms`);
  console.log('Categories are heuristic sampled CPU time.');
  show('Categories', result.categories);
  show('Module top-level evaluation by package', result.packages);
  show('Daemon runtime work by second-outermost repository frame', result.runtime);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { main(); } catch (error) { console.error(error.message); process.exitCode = 1; }
}
