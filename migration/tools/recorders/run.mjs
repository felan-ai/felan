import { spawn, execFileSync } from 'node:child_process';
import { isUtf8 } from 'node:buffer';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, realpathSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { dirname, extname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { assertOriginal } from '../original/setup.mjs';
import { compareSlot } from '../compare-slot.mjs';

export const repo = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const scriptExtensions = new Set(['.mjs', '.js', '.py', '.sh']);
const classes = ['reproduces', 'run-values', 'needs-input', 'differs', 'failed'];
const inputs = 'migration/tools/recorders/inputs/';
const inside = (root, path) => path === root || path.startsWith(root + sep);
const digest = value => createHash('sha256').update(value).digest('hex');

export function files(root, prefix = '') {
  if (!existsSync(join(root, prefix))) return [];
  if (!lstatSync(join(root, prefix)).isDirectory()) return [prefix];
  return readdirSync(join(root, prefix)).sort().flatMap(name => files(root, join(prefix, name)));
}

function safePath(path) {
  return typeof path === 'string' && path !== '' && !isAbsolute(path) && !path.split(/[\\/]/).includes('..');
}

export function validateManifest(root, manifest) {
  if (manifest.version !== 1 || !Array.isArray(manifest.recorders) || !Array.isArray(manifest.supportScripts)) throw Error('Invalid recorder manifest');
  const named = new Set();
  const ids = new Set(manifest.recorders.map(entry => entry.id));
  if (ids.size !== manifest.recorders.length) throw Error('Repeated recorder ID');
  for (const entry of [...manifest.recorders, ...manifest.supportScripts]) {
    if (!safePath(entry.script) || !entry.script.startsWith('crates/') || named.has(entry.script)) throw Error(`Invalid or repeated script: ${entry.script}`);
    named.add(entry.script);
    if (!existsSync(join(root, entry.script))) throw Error(`Missing script: ${entry.script}`);
  }
  const discovered = files(root, 'crates').filter(path => scriptExtensions.has(extname(path)));
  const missing = discovered.filter(path => !named.has(path));
  if (missing.length) throw Error(`Scripts absent from manifest:\n${missing.join('\n')}`);
  for (const entry of manifest.recorders) {
    if (!entry.id || !entry.crate || !Array.isArray(entry.args) || !Array.isArray(entry.needs) || !Array.isArray(entry.replays) || !Array.isArray(entry.writes) || entry.writes.length === 0) throw Error(`Incomplete recorder: ${entry.id}`);
    if (entry.cwd !== '.' && !safePath(entry.cwd)) throw Error(`Invalid cwd: ${entry.id}`);
    for (const path of entry.writes) {
      if (!safePath(path) || !path.startsWith('crates/')) throw Error(`Invalid output: ${entry.id}: ${path}`);
    }
    if (entry.stdout && !entry.writes.includes(entry.stdout)) throw Error(`Undeclared stdout file: ${entry.id}`);
    for (const id of entry.after ?? []) if (!ids.has(id) || id === entry.id) throw Error(`Invalid dependency: ${entry.id}: ${id}`);
    for (const rule of entry.values ?? []) {
      if (!safePath(rule.file) || !rule.reason || !['text', 'json'].includes(rule.kind)) throw Error(`Invalid run-value rule: ${entry.id}`);
      if (rule.kind === 'text') new RegExp(rule.pattern, 'g');
      if (rule.kind === 'json' && !Array.isArray(rule.path)) throw Error(`Missing JSON path: ${entry.id}`);
    }
  }
  const pending = new Set(ids);
  while (pending.size) {
    const ready = manifest.recorders.filter(entry => pending.has(entry.id) && !(entry.after ?? []).some(id => pending.has(id)));
    if (!ready.length) throw Error('Recorder dependency cycle');
    for (const entry of ready) pending.delete(entry.id);
  }
  return discovered.length;
}

export function missingInputs(root, entry) {
  if (!entry.needs.some(need => need.startsWith('external-input:'))) return [];
  return entry.args.filter(arg => arg.startsWith(inputs) && !existsSync(join(root, arg)));
}

export function createScratch(root, tracked) {
  const directory = realpathSync(mkdtempSync('/tmp/felan-recorders-'));
  const copy = join(directory, 'repo');
  mkdirSync(copy);
  try {
    const paths = tracked ?? [...new Set([...execFileSync('/usr/bin/git', ['ls-files', '-z'], { cwd: root, maxBuffer: 64 << 20 }).toString().split('\0').filter(Boolean), ...files(root, 'migration/tools/recorders')])];
    for (const path of paths) {
      if (!safePath(path) || path === 'original' || path.startsWith('original/')) throw Error(`Unsafe tracked path: ${path}`);
      const source = join(root, path);
      if (!existsSync(source)) continue;
      const destination = join(copy, path);
      mkdirSync(dirname(destination), { recursive: true });
      if (lstatSync(source).isSymbolicLink()) {
        const target = readlinkSync(source);
        if (isAbsolute(target) || !inside(copy, resolve(dirname(destination), target))) throw Error(`Link leaves scratch copy: ${path}`);
        symlinkSync(target, destination);
      } else copyFileSync(source, destination);
    }
    symlinkSync(realpathSync(join(root, 'original')), join(copy, 'original'), 'dir');
    if (realpathSync(join(copy, 'original')) !== realpathSync(join(root, 'original'))) throw Error('Scratch original link differs');
    return { directory, copy, cleanup: () => rmSync(directory, { recursive: true, force: true }) };
  } catch (error) {
    rmSync(directory, { recursive: true, force: true });
    throw error;
  }
}

function replaceJsonNumbers(text, pattern) {
  JSON.parse(text);
  const tokens = [...text.matchAll(/"(?:\\.|[^"\\])*"|true|false|null|-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?|[{}\[\],:]/g)];
  let index = 0;
  const replacements = [];
  const walk = path => {
    const token = tokens[index++];
    if (token[0] === '{') {
      while (tokens[index][0] !== '}') {
        const key = JSON.parse(tokens[index++][0]);
        index++;
        walk([...path, key]);
        if (tokens[index][0] === ',') index++;
      }
      index++;
    } else if (token[0] === '[') {
      let item = 0;
      while (tokens[index][0] !== ']') {
        walk([...path, String(item++)]);
        if (tokens[index][0] === ',') index++;
      }
      index++;
    } else if (/^-?\d/.test(token[0]) && path.length === pattern.length && path.every((key, i) => pattern[i] === '*' || pattern[i] === key)) {
      replacements.push([token.index, token.index + token[0].length]);
    }
  };
  walk([]);
  for (const [start, end] of replacements.reverse()) text = text.slice(0, start) + '"<run-value>"' + text.slice(end);
  return text;
}

export function normalize(bytes, path, rules) {
  let text = bytes.toString('utf8');
  for (const rule of rules.filter(rule => rule.file === path || path.startsWith(rule.file + '/'))) {
    if (rule.kind === 'text') text = text.replace(new RegExp(rule.pattern, 'g'), rule.replacement ?? '<run-value>');
    else {
      const transform = line => line.trim() ? replaceJsonNumbers(line, rule.path) : line;
      text = path.endsWith('.jsonl') ? text.split('\n').map(transform).join('\n') : transform(text);
    }
  }
  return text;
}

export function firstDifference(before, after) {
  if (before === undefined) return { line: 1, column: 1, detail: 'new file' };
  if (after === undefined) return { line: 1, column: 1, detail: 'deleted file' };
  if (!isUtf8(before) || !isUtf8(after)) {
    let offset = 0;
    while (offset < before.length && offset < after.length && before[offset] === after[offset]) offset++;
    return { line: 1, column: offset + 1, detail: 'binary byte differs' };
  }
  const left = before.toString('utf8').split('\n');
  const right = after.toString('utf8').split('\n');
  let row = 0;
  while (row < left.length && row < right.length && left[row] === right[row]) row++;
  let column = 0;
  while (column < (left[row]?.length ?? 0) && column < (right[row]?.length ?? 0) && left[row][column] === right[row][column]) column++;
  return { line: row + 1, column: column + 1, before: left[row]?.slice(Math.max(0, column - 30), column + 130), after: right[row]?.slice(Math.max(0, column - 30), column + 130) };
}

function readMaybe(path) {
  return existsSync(path) ? readFileSync(path) : undefined;
}

export function compareOutputs(root, copy, entry) {
  const paths = new Set(entry.writes.flatMap(path => [...files(root, path), ...files(copy, path)]));
  const differences = [];
  const runValues = [];
  for (const path of [...paths].sort()) {
    const before = readMaybe(join(root, path));
    const after = readMaybe(join(copy, path));
    if (before && after && before.equals(after)) continue;
    if (before && after && isUtf8(before) && isUtf8(after) && (entry.values ?? []).some(rule => rule.file === path || path.startsWith(rule.file + '/')) && normalize(before, path, entry.values ?? []) === normalize(after, path, entry.values ?? [])) {
      runValues.push({ file: path, reasons: [...new Set((entry.values ?? []).filter(rule => rule.file === path || path.startsWith(rule.file + '/')).map(rule => rule.reason))] });
    } else {
      // With declared run values, the first raw difference is usually one of them: point at what is left after they are taken out.
      const ruled = before && after && isUtf8(before) && isUtf8(after) && (entry.values ?? []).some(rule => rule.file === path || path.startsWith(rule.file + '/'));
      differences.push({ file: path, ...(ruled ? firstDifference(Buffer.from(normalize(before, path, entry.values)), Buffer.from(normalize(after, path, entry.values))) : firstDifference(before, after)), ...(ruled ? { detail: 'after the declared run values' } : {}) });
    }
  }
  return { id: entry.id, class: differences.length ? 'differs' : runValues.length ? 'run-values' : 'reproduces', files: paths.size, differences, runValues };
}

function overlap(left, right) {
  return left === right || left.startsWith(right + '/') || right.startsWith(left + '/');
}

export function withSlot(entry, slot) {
  const usesSlot = entry.env?.FELAN_COMPARE_SLOT || (entry.resources ?? []).some(resource => /FELAN_COMPARE_SLOT=|felan-session-compare/.test(resource));
  return { ...entry, env: { ...entry.env, FELAN_COMPARE_SLOT: String(slot) }, resources: [...(entry.resources ?? []), ...(usesSlot ? [`comparison-slot:${slot}`] : [])] };
}

export function conflicts(left, right) {
  return (left.resources ?? []).some(resource => (right.resources ?? []).includes(resource)) || left.writes.some(a => right.writes.some(b => overlap(a, b)));
}

const children = new Set();
function stopChild(child) {
  try { process.kill(-child.pid, 'SIGKILL'); } catch (error) { if (error.code !== 'ESRCH') throw error; }
}

export async function execute(copy, directory, entry) {
  if (entry.invocations) {
    const outputs = [];
    for (const invocation of entry.invocations) {
      const result = await execute(copy, directory, { ...entry, ...invocation, invocations: undefined });
      if (result.class === 'failed') return result;
      outputs.push(result.stdout);
    }
    return { stdout: outputs.join('\n'), stderr: '' };
  }
  const runtime = entry.fixturePrefix ? realpathSync(mkdtempSync(`/tmp/${entry.fixturePrefix}`)) : join('/tmp', relative(realpathSync('/tmp'), directory), 'runs', entry.id.replaceAll('/', '_'));
  for (const name of ['home', 'agent', 'tmp', 'bin']) mkdirSync(join(runtime, name), { recursive: true });
  for (const name of ['claude', 'agy']) writeFileSync(join(runtime, 'bin', name), '#!/bin/sh\nexit 127\n', { mode: 0o755 });
  const env = { PATH: `${join(runtime, 'bin')}:${process.env.PATH}`, HOME: join(runtime, 'home'), TMPDIR: join(runtime, 'tmp'), FELAN_AGENT_DIR: join(runtime, 'agent'), PI_CODING_AGENT_DIR: join(runtime, 'agent'), FELAN_DEPENDENCY_INSTALLS: 'deny', FELAN_DAEMON_FIXTURE_HOST_IO: '1', FELAN_COMPARE_SLOT: process.env.FELAN_COMPARE_SLOT ?? '6', LANG: 'en_US.UTF-8', LC_ALL: 'en_US.UTF-8', ...entry.env };
  for (const key of Object.keys(env)) env[key] = env[key].replaceAll('{runtime}', runtime);
  for (const key of ['HOME', 'FELAN_AGENT_DIR', 'PI_CODING_AGENT_DIR']) if (inside(runtime, env[key])) mkdirSync(env[key], { recursive: true });
  const command = extname(entry.script) === '.sh' ? 'bash' : extname(entry.script) === '.py' ? 'python3' : process.execPath;
  const script = join(copy, entry.script);
  if (!inside(copy, realpathSync(script))) throw Error(`Recorder resolves outside scratch: ${entry.script}`);
  if (entry.replace) for (const path of entry.writes) rmSync(join(copy, path), { force: true, recursive: true });
  return new Promise((resolvePromise, reject) => {
    const child = spawn(command, [script, ...entry.args.map(arg => arg.replaceAll('{runtime}', runtime))], { cwd: join(copy, entry.cwd), env, detached: true, stdio: ['ignore', 'pipe', 'pipe'] });
    children.add(child);
    const chunks = { stdout: [], stderr: [] };
    let bytes = 0, timedOut = false, overflow = false;
    for (const stream of ['stdout', 'stderr']) child[stream].on('data', data => {
      bytes += data.length;
      if (bytes <= (16 << 20)) chunks[stream].push(data);
      else { overflow = true; stopChild(child); }
    });
    const timeout = setTimeout(() => { timedOut = true; stopChild(child); }, (entry.timeoutSeconds ?? 180) * 1000);
    child.on('error', error => { clearTimeout(timeout); children.delete(child); reject(error); });
    child.on('close', (code, signal) => {
      clearTimeout(timeout);
      children.delete(child);
      stopChild(child);
      const stdout = Buffer.concat(chunks.stdout).toString();
      const stderr = Buffer.concat(chunks.stderr).toString();
      if (code !== 0 || timedOut || overflow || /\b(?:SKIP|Skipping)\b/.test(stdout + stderr)) {
        resolvePromise({ id: entry.id, class: 'failed', error: timedOut ? 'Timed out' : overflow ? 'Output exceeded 16 MiB' : `Exit ${code ?? signal}`, stdout, stderr });
      } else {
        if (entry.stdout) writeFileSync(join(copy, entry.stdout), stdout);
        resolvePromise({ stdout, stderr });
      }
    });
  }).finally(() => { if (entry.fixturePrefix) rmSync(runtime, { force: true, recursive: true }); });
}

export async function schedule(entries, jobs, run, report = () => {}) {
  const pending = [...entries], active = new Map(), finished = new Set(), results = [];
  while (pending.length || active.size) {
    let started = false;
    for (let i = 0; i < pending.length && active.size < jobs;) {
      const entry = pending[i];
      if ((entry.after ?? []).some(id => entries.some(other => other.id === id) && !finished.has(id)) || [...active.values()].some(other => conflicts(entry, other.entry))) { i++; continue; }
      pending.splice(i, 1);
      const promise = Promise.resolve().then(() => run(entry)).catch(error => ({ id: entry.id, class: 'failed', error: error.message })).then(result => ({ entry, result }));
      active.set(entry.id, { entry, promise });
      started = true;
    }
    if (!active.size) throw Error('No runnable recorder');
    if (started && active.size < jobs && pending.length) continue;
    const { entry, result } = await Promise.race([...active.values()].map(item => item.promise));
    active.delete(entry.id);
    finished.add(entry.id);
    results.push(result);
    report(result);
  }
  return results;
}

function printResult(result) {
  console.log(`${result.class.padEnd(10)} ${result.id}`);
  for (const difference of result.differences ?? []) console.log(`  ${difference.file}:${difference.line}:${difference.column} ${difference.detail ?? ''}\n    before ${JSON.stringify(difference.before)}\n    after  ${JSON.stringify(difference.after)}`);
  for (const value of result.runValues ?? []) console.log(`  ${value.file}: ${value.reasons.join('; ')}`);
  for (const path of result.missing ?? []) console.log(`  ${path} is not there. The README of the recorder's crate says where it comes from.`);
  if (result.class === 'failed') console.log(`  ${result.error}\n${(result.stderr || result.stdout || '').slice(-3000)}`);
}

export async function main(argv = process.argv.slice(2)) {
  const { values } = parseArgs({ args: argv, options: { only: { type: 'string', multiple: true }, list: { type: 'boolean' }, jobs: { type: 'string', default: '1' }, slot: { type: 'string' } }, strict: true });
  if (!/^[1-9]\d*$/.test(values.jobs) || Number(values.jobs) > 32) throw Error('--jobs must be an integer from 1 to 32');
  if (values.slot !== undefined && !/^[1-9]$/.test(values.slot)) throw Error('--slot must be an integer from 1 to 9');
  const slot = values.slot === undefined ? 0 : compareSlot({ FELAN_COMPARE_SLOT: values.slot });
  const manifest = JSON.parse(readFileSync(new URL('manifest.json', import.meta.url), 'utf8'));
  validateManifest(repo, manifest);
  const entries = manifest.recorders.filter(entry => !values.only || values.only.some(only => entry.id === only || entry.crate === only || entry.script === only)).map(entry => slot ? withSlot(entry, slot) : entry);
  if (!entries.length) throw Error('No matching recorder');
  for (const only of values.only ?? []) if (!entries.some(entry => [entry.id, entry.crate, entry.script].includes(only))) throw Error(`Unknown recorder or crate: ${only}`);
  if (values.list) {
    console.log('Recorder | Working directory | Command | Needs | Writes | Replays');
    for (const entry of entries) console.log([entry.id, entry.cwd, (entry.invocations ?? [{ args: entry.args, stdout: entry.stdout }]).map(invocation => [...Object.entries(entry.env ?? {}).map(([key, value]) => `${key}=${JSON.stringify(value)}`), entry.script, ...invocation.args].join(' ') + (invocation.stdout ? ` > ${invocation.stdout}` : '')).join('; '), entry.needs.join(', '), entry.writes.join(', '), entry.replays.map(test => `${test.crate} ${test.target === 'lib' ? '--lib' : `--test ${test.target}`}`).join(', ')].join(' | '));
    return 0;
  }
  if (process.version !== 'v22.23.4') throw Error('Record with Node.js 22.23.4');
  assertOriginal();
  const started = performance.now();
  const scratch = createScratch(repo);
  const stop = () => { for (const child of children) stopChild(child); };
  const interrupted = signal => { stop(); scratch.cleanup(); process.exit(signal === 'SIGINT' ? 130 : 143); };
  const onInt = () => interrupted('SIGINT'), onTerm = () => interrupted('SIGTERM');
  process.once('SIGINT', onInt);
  process.once('SIGTERM', onTerm);
  try {
    console.log(`Original ${readFileSync(join(repo, 'migration/ORIGINAL'), 'utf8').trim()}, ${entries.length} recorders, ${values.jobs} jobs`);
    const baseline = new Map(files(scratch.copy, 'crates').map(path => [path, digest(readFileSync(join(scratch.copy, path)))]));
    const results = await schedule(entries, Number(values.jobs), async entry => {
      const missing = missingInputs(repo, entry);
      if (missing.length) return { id: entry.id, class: 'needs-input', missing };
      const result = await execute(scratch.copy, scratch.directory, entry);
      return result.class === 'failed' ? result : compareOutputs(repo, scratch.copy, entry);
    }, printResult);
    const undeclared = files(scratch.copy, 'crates').filter(path => baseline.get(path) !== digest(readFileSync(join(scratch.copy, path))) && !entries.some(entry => entry.writes.some(output => overlap(path, output))));
    const deleted = [...baseline.keys()].filter(path => !existsSync(join(scratch.copy, path)) && !entries.some(entry => entry.writes.some(output => overlap(path, output))));
    if (undeclared.length || deleted.length) {
      const result = { id: 'output-audit', class: 'failed', error: `Undeclared changes:\n${[...undeclared, ...deleted].join('\n')}` };
      results.push(result);
      printResult(result);
    }
    const counts = Object.fromEntries(classes.map(name => [name, results.filter(result => result.class === name).length]));
    console.log(`Summary ${JSON.stringify(counts)}, wall ${((performance.now() - started) / 1000).toFixed(3)}s`);
    return counts.differs || counts.failed ? 1 : 0;
  } finally {
    stop();
    scratch.cleanup();
    process.removeListener('SIGINT', onInt);
    process.removeListener('SIGTERM', onTerm);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().then(code => { process.exitCode = code; }).catch(error => { console.error(error.message); process.exitCode = 1; });
}
