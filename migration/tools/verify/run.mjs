#!/usr/bin/env node
import { spawn, execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { closeSync, copyFileSync, lstatSync, mkdirSync, openSync, readFileSync, readdirSync, readlinkSync, renameSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { homedir, loadavg } from 'node:os';
import { basename, dirname, join, relative, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { compareSlot, slotRoots } from '../compare-slot.mjs';
import { assertOriginal, pin } from '../original/setup.mjs';

export const repo = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
export const nextestCommand = ['/opt/homebrew/bin/cargo', 'nextest', 'run'];
export const stages = ['build', 'static', 'tools', 'session', 'extra', 'cli', 'acp', 'tmux', 'package', 'linux', 'recorders'];
export const hosts = ['m1', 'k4', 'k4-title', 'k7', 'k7b', 'k8', 'packaged', 'k9', 'k12', 'k16', 'k18', 'k15', 'k19', 'k20'];
const sessionRunners = ['k15', 'k19', 'k20', 'k33', 'k37', 'store-reopen', 'restored-reads', 'restored-powerline', 'k40', 'k42', 'k44', 'k45', 'k46', 'k46e', 'k48', 'k49', 'pf3i'];
const cargoEnv = { CARGO: nextestCommand[0], CARGO_TARGET_DIR: process.env.CARGO_TARGET_DIR || '/tmp/felan-rust-target/parent', CARGO_INCREMENTAL: '0', CARGO_PROFILE_DEV_DEBUG: '0', CARGO_NET_OFFLINE: 'true' };
const q = value => `'${String(value).replaceAll("'", "'\\''")}'`;
const command = args => args.map(q).join(' ');
const cargo = args => command(['nice', '-n', '10', ...args]);
const node = args => command(['node', ...args]);
const git = args => execFileSync('/usr/bin/git', args, { cwd: repo, maxBuffer: 64 << 20 });
const read = file => readFileSync(file, 'utf8');
const recorderManifest = JSON.parse(read(new URL('../recorders/manifest.json', import.meta.url)));
const recorderPaths = [...recorderManifest.recorders.flatMap(entry => [entry.script, ...entry.writes]), ...recorderManifest.supportScripts.map(entry => entry.script)];
const json = (file, value) => writeFileSync(file, JSON.stringify(value, null, 2) + '\n');

export function parseSlots(text = '1-6') {
  const slots = text.split(',').flatMap(part => {
    if (/^[1-9]$/.test(part)) return [compareSlot({ FELAN_COMPARE_SLOT: part })];
    const match = /^([1-9])-([1-9])$/.exec(part);
    if (!match || Number(match[1]) > Number(match[2])) throw Error(`Invalid slots: ${text}`);
    return Array.from({ length: Number(match[2]) - Number(match[1]) + 1 }, (_, i) => Number(match[1]) + i);
  });
  if (new Set(slots).size !== slots.length) throw Error(`Repeated slots: ${text}`);
  return slots;
}

export function workspaceGraph(metadata) {
  const members = new Set(metadata.workspace_members);
  const packages = metadata.packages.filter(p => members.has(p.id));
  const names = new Set(packages.map(p => p.name));
  return new Map(packages.map(p => [p.name, {
    ...p, dependencies: p.dependencies.filter(d => names.has(d.name)).map(d => d.name),
    directory: relative(metadata.workspace_root, dirname(p.manifest_path)).replaceAll('\\', '/'),
  }]));
}

export function closure(graph, seeds, reverse = false) {
  const found = new Set(seeds);
  for (const name of found) {
    const next = reverse ? [...graph].filter(([, p]) => p.dependencies.includes(name)).map(([n]) => n) : graph.get(name)?.dependencies || [];
    for (const dependency of next) found.add(dependency);
  }
  return found;
}

export function changedCrates(paths, graph) {
  if (paths.some(p => ['Cargo.toml', 'Cargo.lock', 'clippy.toml', '.config/nextest.toml', 'migration/ORIGINAL'].includes(p) || p.startsWith('contract/'))) return new Set(graph.keys());
  return closure(graph, [...graph].filter(([, p]) => paths.some(path => path === p.directory || path.startsWith(p.directory + '/'))).map(([name]) => name), true);
}

export function selectAffected(paths, graph) {
  const selection = { full: false, stages: new Set(), hosts: new Set(), runners: new Set(), tools: new Set(), daemon: false, client: false };
  const daemon = closure(graph, ['felan-daemon-bin']);
  // felan-cli embeds the daemon, so the client closure stops at felan-daemon-bin. felan-client calls only
  // felan_daemon::target, which needs felan-protocol and felan-json, so the closure does not follow felan-daemon's
  // dependencies either. A crate the client reaches on its own way, such as the protocol, selects the Rust client
  // against the TypeScript daemon as well.
  const clientGraph = new Map([...graph].filter(([name]) => name !== 'felan-daemon-bin').map(([name, p]) => [name, { ...p, dependencies: name === 'felan-daemon' ? [] : p.dependencies.filter(d => d !== 'felan-daemon-bin') }]));
  const clients = closure(clientGraph, [...clientGraph.keys()].filter(n => n.startsWith('felan-tui') || ['felan-client', 'felan-acp', 'felan-cli'].includes(n)));
  for (const path of paths) {
    if (path === 'migration/ORIGINAL' || path.startsWith('migration/session-cases/') || path.startsWith('migration/tools/recorders/') || recorderPaths.some(input => path === input || path.startsWith(input + '/'))) selection.stages.add('recorders');
    if ((/\.(md|html)$/.test(path) || path.startsWith('docs/')) && !/(?:^|\/)(?:reference(?:-[^/]+)?|artifacts|fixtures)(?:\/|$)/.test(path) && !path.startsWith('contract/')) continue;
    // The original moves with the commit in migration/ORIGINAL. A diff that reaches back before ADR-050 still names its files.
    if (path === 'migration/ORIGINAL' || path.startsWith('migration/tools/original/') || /^(apps|packages)\//.test(path)) { selection.full = true; continue; }
    if (['Cargo.toml', 'Cargo.lock', 'clippy.toml', '.config/nextest.toml'].includes(path) || path.startsWith('contract/')) { selection.full = true; continue; }
    if (path.startsWith('crates/felan-daemon/cases/')) {
      const runner = /record-(session-directory|execution-pages)/.exec(path)?.[1];
      if (runner) selection.runners.add(runner); else selection.full = true;
      continue;
    }
    const pkg = [...graph].find(([, p]) => path.startsWith(p.directory + '/'))?.[0];
    if (pkg) {
      if (daemon.has(pkg)) selection.daemon = true;
      if (clients.has(pkg)) selection.client = true;
      if (!daemon.has(pkg) && !clients.has(pkg)) selection.full = true;
      continue;
    }
    if (path.startsWith('migration/session-cases/tui/')) { hosts.forEach(h => selection.hosts.add(h)); selection.stages.add('tmux'); continue; }
    const packagedRunner = /^migration\/session-cases\/scenarios-packaged\/(antigravity|claude-code-worker)\//.exec(path)?.[1];
    if (packagedRunner) { selection.runners.add(packagedRunner); continue; }
    const host = /^migration\/session-cases\/(?:host\.([^/]+)\.json|(?:reference|scenarios)-([^/]+)\/)/.exec(path);
    if (host) {
      const h = host[1] || host[2];
      if (hosts.includes(h)) selection.hosts.add(h); else selection.full = true;
      continue;
    }
    if (/^migration\/session-cases\/(?:host\.json|reference\/|scenarios\/)/.test(path)) { selection.hosts.add('m1'); continue; }
    const tool = /^migration\/tools\/([^/]+)\//.exec(path)?.[1];
    if (tool) {
      selection.tools.add(tool);
      if (tool === 'session-compare') { selection.stages.add('session'); selection.stages.add('extra'); }
      if (tool === 'tui-compare') { selection.stages.add('tmux'); ['restart-tui', 'tui-history', 'tui-logs', 'stale-client'].forEach(r => selection.runners.add(r)); }
      if (tool === 'cli-compare') { selection.stages.add('cli'); selection.runners.add('restart-cli'); }
      if (tool === 'acp-compare') { selection.stages.add('acp'); selection.runners.add('acp-live-history'); }
      if (tool === 'linux-check') selection.stages.add('linux');
      continue;
    }
    if (path.startsWith('migration/cli-cases/')) { selection.stages.add('cli'); selection.runners.add('restart-cli'); continue; }
    if (path.startsWith('migration/acp-cases/')) { selection.stages.add('acp'); selection.runners.add('acp-live-history'); continue; }
    if (path.startsWith('packaging/')) { selection.stages.add('package'); selection.tools.add('packaging'); continue; }
    const runner = /^migration\/session-cases\/([^/]+)\//.exec(path)?.[1];
    if (sessionRunners.includes(runner)) {
      if (hosts.includes(runner)) selection.hosts.add(runner);
      selection.runners.add(runner);
      continue;
    }
    selection.full = true;
  }
  return selection;
}

export function matchesSelection(job, selection) {
  if (selection.full || selection.stages.has(job.stage)) return true;
  if (job.stage === 'session' && selection.hosts.has(job.host)) return true;
  if (job.stage === 'extra' && selection.runners.has(job.runner)) return true;
  if (selection.daemon && job.daemon === 'rust' && ['session', 'extra', 'cli', 'acp', 'tmux'].includes(job.stage)) return true;
  return selection.client && job.client !== 'ts' && (['cli', 'acp', 'tmux'].includes(job.stage) || (job.stage === 'extra' && ['restart-cli', 'restart-tui', 'acp-live-history', 'tui-history', 'tui-logs', 'stale-client'].includes(job.runner)));
}

export function selectJobs(inventory, { tier, selection, changedTools = new Set(), requested } = {}) {
  const all = tier === 'full' || tier === 'affected' && selection.full;
  let jobs;
  if (tier === 'perf') jobs = inventory.filter(j => j.stage === 'perf');
  else if (requested) jobs = inventory.filter(j => requested.includes(j.stage) && j.stage !== 'perf');
  else if (all) jobs = inventory.filter(j => j.stage !== 'perf');
  else jobs = inventory.filter(j => j.stage === 'static' || j.id === 'home-directory-count' || (j.testFile && changedTools.has(j.testFile.startsWith('packaging/') ? 'packaging' : j.testFile.split('/')[2])) || (tier === 'affected' && matchesSelection(j, selection)));
  if (requested && tier === 'perf') jobs = jobs.filter(j => requested.includes(j.stage));
  if (!requested && tier === 'affected' && jobs.some(j => j.needsBinaries) && !jobs.some(j => j.id === 'build')) jobs.unshift(inventory.find(j => j.id === 'build'));
  if (jobs.some(j => j.id === 'extra-tls-probe') && !jobs.some(j => j.id === 'tls-probe-build')) jobs.push(inventory.find(j => j.id === 'tls-probe-build'));
  const ids = new Set(jobs.map(j => j.id));
  jobs = jobs.map(job => ({ ...job, deps: (job.deps || []).filter(d => ids.has(d)) }));
  if (!all && !requested && tier !== 'perf') {
    const checks = jobs.filter(j => j.stage === 'static').map(j => j.id);
    jobs = jobs.map(job => job.testFile || job.id === 'home-directory-count' ? { ...job, deps: [...job.deps, ...checks], continueAfterFailure: true } : job);
  }
  return jobs;
}

export function treeIdentity() {
  const digest = createHash('sha256');
  const paths = git(['ls-files', '-z', '--cached', '--others', '--exclude-standard', '--', 'Cargo.toml', 'Cargo.lock', 'crates', 'contract']).toString().split('\0').filter(Boolean);
  for (const path of [...new Set(paths)].sort()) {
    digest.update(path + '\0');
    const info = lstatSync(join(repo, path), { throwIfNoEntry: false });
    digest.update(!info ? 'deleted' : info.isSymbolicLink() ? `link:${readlinkSync(join(repo, path))}` : `${info.mode & 0o777}:`);
    if (info?.isFile()) digest.update(readFileSync(join(repo, path)));
    digest.update('\0');
  }
  return { head: git(['rev-parse', 'HEAD']).toString().trim(), digest: digest.digest('hex') };
}

export function verifyBinaries(out, identity) {
  let built;
  try { built = JSON.parse(read(join(out, 'built-from'))); } catch { throw Error(`Missing or old built-from record in ${out}; run the build stage`); }
  if (built.head !== identity.head || built.digest !== identity.digest) throw Error(`Binaries in ${out} do not match HEAD and the current Rust source digest; run the build stage`);
  for (const name of ['felan', 'felan-daemon']) {
    const hash = createHash('sha256').update(readFileSync(join(out, name))).digest('hex');
    if (built.binaries?.[name] !== hash) throw Error(`Binary digest mismatch: ${join(out, name)}`);
  }
}

export function discoverTests(root = repo) {
  const files = [];
  for (const entry of readdirSync(join(root, 'migration/tools'), { withFileTypes: true })) {
    if (entry.isDirectory()) for (const file of readdirSync(join(root, 'migration/tools', entry.name))) if (file.endsWith('.test.mjs')) files.push(`migration/tools/${entry.name}/${file}`);
  }
  for (const file of readdirSync(join(root, 'packaging'))) if (file.endsWith('.test.mjs')) files.push(`packaging/${file}`);
  return files.sort();
}

export function staticJobs(packages, graph, full = false) {
  const selected = [...packages].sort();
  const scope = full ? ['--workspace'] : selected.flatMap(p => ['-p', p]);
  const features = full ? ['migration'] : selected.filter(p => graph.get(p)?.features?.migration).map(p => `${p}/migration`);
  const featureArgs = features.length ? ['--features', features.join(',')] : [];
  const jobs = [{ id: 'format', stage: 'static', locks: ['cargo'], steps: [{ command: cargo(['cargo-fmt', 'fmt', '--all', '--check']), log: 'fmt.log', parse: 'fmt' }] }];
  if (!selected.length && !full) return jobs;
  const lint = (id, args, log) => ({ id, stage: 'static', locks: ['cargo'], steps: [{ command: cargo(['cargo-clippy', 'clippy', '--locked', ...scope, '--all-targets', ...args, '--', '-D', 'warnings']), log }] });
  if (full || !featureArgs.length) jobs.push(lint('clippy', [], 'clippy.log'));
  if (featureArgs.length) jobs.push(lint('clippy-migration', featureArgs, 'clippy-migration.log'));
  const tests = (id, testScope, args) => jobs.push({ id, stage: 'static', locks: ['cargo'], comparisonWeight: 3, steps: [{ command: cargo([...nextestCommand, '--locked', ...testScope, ...args, '--no-fail-fast']), log: `${id}.log`, parse: 'nextest' }] });
  if (full) tests('test-migration', scope, featureArgs);
  else {
    const migration = selected.filter(p => graph.get(p)?.features?.migration);
    const plain = selected.filter(p => !graph.get(p)?.features?.migration);
    if (migration.length) tests('test-migration', migration.flatMap(p => ['-p', p]), ['--features', 'migration']);
    if (plain.length) tests('test', plain.flatMap(p => ['-p', p]), []);
  }
  return jobs;
}

export async function createJobs({ out, identity, tests = discoverTests(), graph = new Map(), packages = new Set(graph.keys()), fullStatic = true, tmux = true, shardSize = 30, listScenarios } = {}) {
  const C = join(out, 'felan'), D = join(out, 'felan-daemon');
  const jobs = [];
  const add = (id, stage, args, properties = {}) => {
    const { env = {}, parse, ...rest } = properties;
    const job = { id, stage, deps: [], locks: [], ...rest, env, steps: [{ command: Array.isArray(args) ? node(args) : args, log: `${id}.log`, parse }] };
    jobs.push(job); return job;
  };
  const build = add('build', 'build', cargo(['/opt/homebrew/bin/cargo', 'build', '--locked', '--release', '-p', 'felan-cli', '-p', 'felan-daemon-bin']), { locks: ['cargo'], estimate: 150 });
  build.after = () => {
    const current = treeIdentity();
    if (JSON.stringify(identity) !== JSON.stringify(current)) throw Error('Rust sources changed during the release build');
    const binaries = {};
    for (const name of ['felan', 'felan-daemon']) {
      // A new file each time, because comparison tools hard-link the binaries of the previous build.
      copyFileSync(join(cargoEnv.CARGO_TARGET_DIR, 'release', name), join(out, `${name}.new`));
      renameSync(join(out, `${name}.new`), join(out, name));
      binaries[name] = createHash('sha256').update(readFileSync(join(out, name))).digest('hex');
    }
    json(join(out, 'built-from'), { ...identity, binaries });
  };
  build.reportBinaries = true;
  jobs.push(...staticJobs(packages, graph, fullStatic));
  for (const file of tests) {
    const fixedRoot = /migration\/tools\/(cli|acp)-compare\//.exec(file)?.[1];
    add(`tools-${file.replaceAll('/', '-')}`, 'tools', ['--test', file], { locks: ['tools', ...(fixedRoot ? [fixedRoot] : [])], slot: true, parse: 'tap', testFile: file, env: { FELAN_TEST_DAEMON: '' } }).steps[0].log = `tools-${basename(dirname(file))}-${basename(file)}.log`;
  }
  add('home-directory-count', 'tools', `{ ${command(['/usr/bin/git', 'grep', '-l', '-e', homedir()])} -e "$(scutil --get LocalHostName)" -e 'Mac\\.localdomain' -- .; e=$?; [ "$e" = 0 ] || [ "$e" = 1 ]; } | wc -l | tr -d ' '`, { parse: 'home', locks: ['tools'] });
  for (const side of ['rust', 'ts']) add(`tools-live-process-${side}`, 'tools', ['--test', 'migration/tools/session-compare/live-process.test.mjs'], { slot: true, needsBinaries: true, deps: ['build'], env: { FELAN_TEST_DAEMON: side === 'ts' ? 'ts' : D }, parse: 'tap', daemon: side });
  for (const side of ['rust', 'ts']) for (const host of hosts) {
    const daemon = side === 'rust' ? ['--daemon-cmd', D] : ['--daemon', 'ts'];
    const runner = ['k15', 'k19', 'k20'].includes(host) ? `migration/session-cases/${host}/record.mjs` : 'migration/tools/session-compare/run.mjs';
    const env = { FELAN_COMPARE_HOST: host, ...(host === 'k18' ? { PI_OFFLINE: '1' } : {}) };
    add(`session-${side}-${host}`, 'session', [runner, 'compare', ...daemon], { deps: ['build'], needsBinaries: true, slot: true, host, daemon: side, env, locks: ['k9', 'k18'].includes(host) ? ['port-39179'] : host === 'k16' ? ['port-39180'] : host === 'k8' ? ['port-41081', 'port-41082'] : [], parse: 'matched', estimate: 30 });
  }
  const recorderPorts = recorderManifest.recorders.flatMap(entry => (entry.resources || []).filter(resource => /^port:\d+$/.test(resource)).map(resource => resource.replace(':', '-')));
  add('recorders', 'recorders', command(['nice', '-n', '15', 'node', 'migration/tools/recorders/run.mjs', '--jobs', '2', '--slot']) + ' "$FELAN_COMPARE_SLOT"', { slot: true, comparisonWeight: 2, locks: [...new Set([...jobs.filter(job => job.stage === 'session').flatMap(job => job.locks), ...recorderPorts])], parse: 'recorders', estimate: 180 });
  const extra = (name, runner, args, side, properties = {}) => add(`extra-${name}`, 'extra', args, { deps: ['build'], needsBinaries: true, slot: true, daemon: side, runner, parse: 'last', estimate: 40, ...properties });
  for (const side of ['ts', 'rust']) {
    const d = side === 'ts' ? 'ts' : D, a = side === 'ts' ? ['--daemon', 'ts'] : ['--daemon-cmd', D];
    extra(`session-directory-${side}`, 'session-directory', ['crates/felan-daemon/cases/record-session-directory.mjs', 'compare', ...a], side);
    if (side === 'ts') extra('execution-pages-ts', 'execution-pages', ['crates/felan-daemon/cases/record-execution-pages.mjs', 'compare', '--daemon', 'ts'], side);
    extra(`bash-cap-${side}`, 'k15', ['migration/session-cases/k15/record-bash-foreground-cap.mjs', 'compare', ...a], side);
    for (const runner of ['antigravity', 'claude-code-worker']) extra(`${runner}-${side}`, runner, [`migration/session-cases/scenarios-packaged/${runner}/record.mjs`, ...(side === 'rust' ? [`--daemon-cmd=${D}`] : [])], side);
    extra(`restart-cli-${side}-daemon`, 'restart-cli', ['migration/cli-cases/restart/run.mjs', 'compare', ...['control-only', 'active', 'lost', 'refused', 'force', 'no-hold'].flatMap(n => ['--only', n]), '--client-cmd', C, ...(side === 'rust' ? ['--daemon-cmd', D] : [])], side, { locks: ['cli'] });
    extra(`restart-tui-${side}-daemon`, 'restart-tui', ['migration/tools/tui-compare/scenarios/restart/run.mjs', 'compare', ...['relaunch', 'refused', 'no-hold'].flatMap(n => ['--scenario', n]), '--client-cmd', C, ...(side === 'rust' ? ['--daemon-cmd', D] : [])], side, { locks: ['cli'] });
    extra(`acp-live-history-${side}-daemon`, 'acp-live-history', ['migration/acp-cases/live-history/run.mjs', 'compare', C, d], side);
    extra(`tui-history-root-${side}-daemon`, 'tui-history', ['migration/tools/tui-compare/scenarios/history/run.mjs', 'compare', C, d], side);
    extra(`tui-logs-${side === 'ts' ? 'ts-daemon' : 'own-daemon'}`, 'tui-logs', ['migration/tools/tui-compare/scenarios/logs/run.mjs', '--clients', 'ts,rust', '--pair', `ts,${side}`], side, { env: { FELAN_TUI_RUST_CLIENT: C } });
    for (const runner of ['k33', 'k37']) extra(`${runner}-${side}`, runner, [`migration/session-cases/${runner}/record.mjs`, 'compare', ...a], side);
    extra(`store-reopen-${side}`, 'store-reopen', ['migration/session-cases/store-reopen/run.mjs', 'compare', ...a], side);
    for (const runner of ['restored-reads', 'restored-powerline', 'k40', 'k42', 'k44', 'k45', 'k46', 'k46e', 'k48', 'k49']) extra(`${runner}-${side}`, runner, [`migration/session-cases/${runner}/record.mjs`, 'compare', d], side, { estimate: runner === 'k45' ? 170 : 40 });
    extra(`k42-lifecycle-${side}`, 'k42', ['migration/session-cases/k42/lifecycle.mjs', 'compare', d], side);
    extra(`pf3i-${side}`, 'pf3i', ['migration/session-cases/pf3i/record.mjs', 'compare', d, ...(side === 'rust' ? ['1'] : [])], side);
  }
  extra('acp-live-history-ts-client', 'acp-live-history', ['migration/acp-cases/live-history/run.mjs', 'compare', 'ts', D], 'rust');
  extra('pf3i-rust-4-threads', 'pf3i', ['migration/session-cases/pf3i/record.mjs', 'compare', D, '4'], 'rust');
  // The runner takes the original's client and daemon as the reference itself, so there is one job and not one for each daemon.
  extra('stale-client', 'stale-client', ['migration/tools/tui-compare/scenarios/v19.mjs', '--client-new', C], 'rust', { estimate: 150 });
  add('tls-probe-build', 'extra', cargo(['/opt/homebrew/bin/cargo', 'build', '--locked', '-p', 'felan-tls', '--features', 'websocket', '--example', 'tls-probe']), { locks: ['cargo'] }).steps[0].log = 'tls-probe-build.log';
  add('extra-tls-probe', 'extra', command(['packaging/tls.sh', join(cargoEnv.CARGO_TARGET_DIR, 'debug/examples/tls-probe'), 'native']), { deps: ['tls-probe-build'], slot: true, runner: 'tls-probe', parse: 'last' });
  for (const stage of ['cli', 'acp']) for (const side of ['ts', 'rust']) add(`${stage}-${side}`, stage, [`migration/tools/${stage}-compare/run.mjs`, 'compare', '--client-cmd', C, ...(side === 'ts' ? ['--daemon', 'ts'] : ['--daemon-cmd', D])], { deps: ['build'], needsBinaries: true, locks: [stage], comparison: true, daemon: side, parse: 'last', estimate: 45 });
  // The original's client on the Rust daemon, which is what a user has who updates the daemon first.
  add('cli-ts-client-rust-daemon', 'cli', ['migration/tools/cli-compare/run.mjs', 'compare', '--client', 'ts', '--daemon-cmd', D], { deps: ['build'], needsBinaries: true, locks: ['cli'], comparison: true, daemon: 'rust', client: 'ts', parse: 'last', estimate: 110 });
  if (tmux) for (const catalog of ['m1', 'k4', 'packaged']) {
    const hostArgs = catalog === 'm1' ? [] : ['--host-config', catalog === 'k4' ? 'migration/session-cases/tui/host.k4.json' : 'original/apps/felan/src/host.json'];
    const ids = await listScenarios(hostArgs);
    if (!ids.length || new Set(ids).size !== ids.length || ids.some(id => !/^[\w.-]+$/.test(id))) throw Error(`Invalid --list output for ${catalog}`);
    for (const mode of ['ts', 'own']) for (let i = 0; i < ids.length; i += shardSize) {
      const shard = Math.floor(i / shardSize) + 1;
      const scenarios = ids.slice(i, i + shardSize);
      const locks = [...(scenarios.some(id => ['k8-web-fetch', 'm3-web-search'].includes(id)) ? ['port-41081'] : []), ...(scenarios.includes('k8-mcp') ? ['port-41082'] : [])];
      const job = add(`tmux-${catalog}-${mode}-${shard}`, 'tmux', ['migration/tools/tui-compare/run.mjs', ...hostArgs, '--clients', 'ts,rust', '--pair', mode === 'ts' ? 'ts,ts' : 'ts,rust', ...scenarios.flatMap(id => ['--scenario', id])], { deps: ['build'], needsBinaries: true, slot: true, daemon: mode === 'own' ? 'rust' : 'ts', catalog, locks, parse: 'tmux', estimate: 360, env: { FELAN_TUI_RUST_CLIENT: C, FELAN_TUI_RUST_DAEMON: mode === 'own' ? 'self' : D } });
      if (ids.length <= shardSize) job.steps[0].log = `tmux-${catalog}-${mode}.log`;
    }
  }
  // The package build is a second full release build. It holds the cargo lock so that it never overlaps the others.
  const packageJob = add('package', 'package', '', { locks: ['cargo'], estimate: 180, parse: 'last' });
  const target = 'aarch64-apple-darwin';
  packageJob.steps = [{ command: `out=$(mktemp -d /tmp/felan-artifacts.XXXXXXXX)\ntrap 'rm -rf -- "$out"' EXIT\n${command(['packaging/build.sh', identity.head, target, 'baseline'])} "$out" > ${q(join(out, 'package-build.log'))} 2>&1; e=$?; echo "build exit $e"; failed=$e\n${command(['packaging/links.sh', target])} "$out/${target}/baseline/felan" > ${q(join(out, 'package-links.log'))} 2>&1; e=$?; echo "links exit $e :: $(tail -1 ${q(join(out, 'package-links.log'))} | cut -c1-160)"; [ "$e" = 0 ] || failed=1\nV=$(node -p "require('./original/apps/felan/package.json').version")\nmain=$(packaging/pack.mjs "$V" "$out" main 2>${q(join(out, 'package-pack.log'))}); e=$?; [ "$e" = 0 ] || failed=1\nplatform=$(packaging/pack.mjs "$V" "$out" ${target} "$out/${target}/baseline/felan" 2>>${q(join(out, 'package-pack.log'))}); e=$?; [ "$e" = 0 ] || failed=1\necho "packed: $(basename "$main") $(stat -f %z "$main" 2>/dev/null) bytes, $(basename "$platform") $(stat -f %z "$platform" 2>/dev/null) bytes"\n${command(['packaging/install.sh', target])} "$main" "$platform" > ${q(join(out, 'package-install.log'))} 2>&1; e=$?; echo "install exit $e :: $(tail -1 ${q(join(out, 'package-install.log'))} | cut -c1-160)"; [ "$e" = 0 ] || failed=1\npackaging/check.sh local > ${q(join(out, 'package-check.log'))} 2>&1; e=$?; echo "check exit $e"; [ "$e" = 0 ] || failed=1\nexit "$failed"`, log: 'package.log' }];
  packageJob.env = { FELAN_MACOS_CACHE_SEED: join(homedir(), '.cargo') };
  packageJob.steps[0].command = 'nice -n 10 /bin/bash -o pipefail -c ' + q(packageJob.steps[0].command);
  add('linux', 'linux', command(['migration/tools/linux-check/run.sh', 'all']), { locks: ['docker'], estimate: 1470, parse: 'linux', priority: 1 });
  add('perf-compare', 'perf', `rm -rf migration/tools/perf-compare/results/verify migration/tools/client-perf/results/verify\n${node(['migration/tools/perf-compare/run.mjs', '--rust', D, '--out', 'verify'])}`, { needsBinaries: true, parse: 'last', estimate: 1200 }).steps[0].log = 'perf-daemon.log';
  add('client-perf', 'perf', ['migration/tools/client-perf/run.mjs', '--rust-client', C, '--rust-daemon', D, '--client-commit', identity.head, '--daemon-commit', identity.head, '--out', 'verify'], { deps: ['perf-compare'], continueAfterFailure: true, needsBinaries: true, parse: 'perf', estimate: 900 }).steps[0].log = 'perf-client.log';
  return jobs;
}

export function parseResult(kind, text) {
  const lines = text.trim().split('\n');
  if (kind === 'tap') {
    const counts = [...text.matchAll(/^# (pass|fail|cancelled|skipped) (\d+)\s*$/gm)];
    return { text: counts.map(m => `# ${m[1]} ${m[2]}`).join(' '), failed: !counts.some(m => m[1] === 'fail' && m[2] === '0') || counts.some(m => m[1] === 'cancelled' && m[2] !== '0') };
  }
  if (kind === 'recorders') {
    const summary = [...text.matchAll(/^Summary (\{[^\n]+\}), wall [\d.]+s$/gm)].at(-1)?.[1];
    const names = ['reproduces', 'run-values', 'needs-input', 'differs', 'failed'];
    let counts;
    try { counts = JSON.parse(summary); } catch { return { text: 'missing recorder summary', failed: true }; }
    if (!names.every(name => Number.isSafeInteger(counts[name]) && counts[name] >= 0)) return { text: 'invalid recorder summary', failed: true };
    return { text: names.map(name => `${name} ${counts[name]}`).join(' '), failed: counts.differs !== 0 || counts.failed !== 0 };
  }
  if (kind === 'matched') { const matched = (text.match(/ matched$/gm) || []).length; return { text: `matched ${matched}`, matched }; }
  if (kind === 'tmux') { const pass = (text.match(/^PASS/gm) || []).length, fail = (text.match(/^FAIL/gm) || []).length; return { text: `PASS ${pass} FAIL ${fail}`, pass, fail }; }
  if (kind === 'fmt') return { text: text.includes('Diff in') ? `FMT_DIFF ${(text.match(/^Diff in/gm) || []).length}` : '' };
  if (kind === 'home') return { text: `tracked files that name the home directory or this machine: ${text.trim()} (10 are known)` };
  if (kind === 'nextest') {
    const summary = [...text.matchAll(/Summary\s+\[[^\]]+\]\s+\d+ tests run:\s*([^\r\n]+)/g)].at(-1)?.[1];
    if (!summary) return { text: 'missing nextest summary', failed: true };
    const counts = Object.fromEntries(['passed', 'failed', 'skipped'].map(key => [key, Number(new RegExp(`(\\d+) ${key}`).exec(summary)?.[1] || 0)]));
    return { text: `passed ${counts.passed} failed ${counts.failed} skipped ${counts.skipped}`, counts, failed: counts.failed !== 0 };
  }
  if (kind === 'linux') return { text: lines.filter(l => /matched|passing|failing|Linux pair|smoke|exit/.test(l)).slice(-30).map(l => l.slice(0, 200)).join('\n') };
  if (kind === 'perf') return { text: lines.filter(l => /^Round|workloads completed|: /.test(l) && !/ExperimentalWarning|trace-warnings/.test(l)).slice(-14).map(l => l.slice(0, 200)).join('\n') };
  return { text: kind === 'last' ? lines.filter(Boolean).at(-1)?.slice(0, 110) || '' : '' };
}

// A comparison variable left in the caller's shell, such as FELAN_COMPARE_ONLY, would narrow every job that reads it.
const inheritedComparisonVariable = name => /^FELAN_(COMPARE|TUI_RUST)_/.test(name) || ['FELAN_TEST_DAEMON', 'FELAN_POWERLINE_FIXTURE_ROOT', 'K38_FIXTURE_ROOT', 'PI_OFFLINE'].includes(name);

export function jobEnvironment(job, slot, base = process.env) {
  const env = Object.fromEntries(Object.entries(base).filter(([name]) => !inheritedComparisonVariable(name)));
  return { ...env, ...cargoEnv, ...job.env, ...(slot ? { FELAN_COMPARE_SLOT: String(slot) } : {}) };
}

export function stageSummaries(jobs, results) {
  const lines = [];
  const tests = results.filter(r => r.stage === 'static').flatMap(r => r.parsed).filter(p => p.counts);
  if (tests.length) lines.push(`static tests passed ${tests.reduce((n, p) => n + p.counts.passed, 0)} failed ${tests.reduce((n, p) => n + p.counts.failed, 0)} skipped ${tests.reduce((n, p) => n + p.counts.skipped, 0)}`);
  for (const side of ['rust', 'ts']) if (jobs.some(j => j.stage === 'session' && j.daemon === side)) lines.push(`${side} daemon total matched ${results.filter(r => r.id.startsWith(`session-${side}-`)).reduce((n, r) => n + r.parsed.reduce((s, p) => s + (p.matched || 0), 0), 0)}`);
  for (const catalog of ['m1', 'k4', 'packaged']) for (const mode of ['ts', 'own']) {
    const shards = results.filter(r => r.id.startsWith(`tmux-${catalog}-${mode}-`));
    if (shards.length) lines.push(`tmux ${catalog}, rust client, ${mode} daemon: PASS ${shards.reduce((n, r) => n + r.parsed.reduce((s, p) => s + (p.pass || 0), 0), 0)} FAIL ${shards.reduce((n, r) => n + r.parsed.reduce((s, p) => s + (p.fail || 0), 0), 0)}`);
  }
  if (jobs.some(j => j.stage === 'extra')) lines.push(`cases with their own runner: ${results.filter(r => r.stage === 'extra' && r.code).length} failed`);
  return lines;
}

// Rust tests share the comparison budget so their processor load cannot overlap a full set of client launches.
// A comparison is a slotted job or a CLI or ACP job. A comparison starts only when no
// running comparison started less than startGapMs ago, because the first client and daemon launches are a comparison's
// most expensive moment. A comparison that already ended does not hold back the next one.
export async function runScheduler(jobs, { out, slots = parseSlots(), maxJobs = 6, startGapMs = 0, lockDir, timeoutMs = 90 * 60 * 1000, graceMs = 30000, durations = {}, onEvent = () => {}, beforeJob = () => {}, signalSource = process } = {}) {
  const pending = new Map(jobs.map(j => [j.id, j])), active = new Map(), results = new Map(), locks = new Set(), usedSlots = new Set();
  const counted = job => Boolean(job.slot || job.comparison);
  const weight = job => Math.min(maxJobs, job.comparisonWeight || Number(counted(job)));
  // A job's rank is its own expected duration plus the longest chain of jobs that wait for it, so the release build,
  // which every comparison needs, starts before a longer job that nothing waits for.
  const dependents = new Map(jobs.map(j => [j.id, []]));
  for (const job of jobs) for (const dependency of job.deps || []) dependents.get(dependency).push(job.id);
  const ranks = new Map();
  const rank = id => {
    if (!ranks.has(id)) {
      const job = pending.get(id), own = durations[id] || job.estimate || 0;
      ranks.set(id, own);
      ranks.set(id, own + Math.max(0, ...dependents.get(id).map(rank)));
    }
    return ranks.get(id);
  };
  const files = new Map();
  // Returns the lock files a job holds, or undefined while another run holds one of them.
  const takeFiles = job => {
    const taken = [];
    for (const name of (job.locks || []).filter(machineWide)) {
      const path = join(lockDir, `${name}.lock`);
      if (tryLock(path, { job: job.id })) { taken.push(path); continue; }
      for (const done of taken) rmSync(done, { force: true });
      if (abandoned(path)) throw Error(`${path}${lockHolder(path)}`);
      return undefined;
    }
    return taken;
  };
  const releaseFiles = id => { for (const path of files.get(id) || []) rmSync(path, { force: true }); files.delete(id); };
  const comparisonStarts = new Map();
  if (pending.size !== jobs.length) throw Error('Duplicate job IDs');
  for (const job of jobs) for (const dependency of job.deps || []) if (!pending.has(dependency)) throw Error(`Missing dependency ${dependency} for ${job.id}`);
  let interrupted, activeWeight = 0;
  const signalGroup = (child, signal) => {
    if (!child.pid) return;
    try { process.kill(-child.pid, signal); }
    catch (error) {
      if (error.code === 'ESRCH') return;
      if (error.code === 'EPERM') {
        const states = execFileSync('/bin/ps', ['-ax', '-o', 'pgid=,stat='], { encoding: 'utf8' }).split('\n').flatMap(line => {
          const match = /^\s*(\d+)\s+(\S+)/.exec(line);
          return match && Number(match[1]) === child.pid ? [match[2]] : [];
        });
        if (states.every(state => state.startsWith('Z'))) return;
      }
      throw error;
    }
  };
  const stop = signal => { interrupted ||= signal; for (const state of active.values()) state.stop(signal); };
  const handlers = ['SIGINT', 'SIGTERM'].map(signal => { const handler = () => stop(signal); signalSource.on(signal, handler); return [signal, handler]; });
  const start = (job, slot) => {
    const jobWeight = weight(job);
    activeWeight += jobWeight;
    for (const lock of job.locks || []) locks.add(lock);
    if (slot) usedSlots.add(slot);
    if (counted(job)) comparisonStarts.set(job.id, Date.now());
    const started = Date.now(), deadline = started + (job.timeoutMs || timeoutMs), state = { stop: () => {} };
    active.set(job.id, state);
    onEvent({ type: 'start', job, slot });
    state.promise = (async () => {
      const parsed = []; let code = 0, error;
      try {
        await beforeJob(job);
        for (const step of job.steps) {
          if (interrupted) { code = 130; break; }
          const fd = openSync(join(out, step.log), 'w');
          let timedOut = false;
          const status = await new Promise(resolveStatus => {
            let child;
            try { child = spawn('/bin/bash', ['-o', 'pipefail', '-c', step.command], { cwd: repo, env: jobEnvironment(job, slot), stdio: ['ignore', fd, fd], detached: true }); }
            catch (e) { resolveStatus({ code: 1, error: e.message }); return; }
            let killTimer;
            state.stop = signal => { signalGroup(child, signal); killTimer ??= setTimeout(() => signalGroup(child, 'SIGKILL'), graceMs); };
            const timer = setTimeout(() => { timedOut = true; state.stop('SIGTERM'); }, Math.max(1, deadline - Date.now()));
            child.once('error', e => resolveStatus({ code: 1, error: e.message }));
            child.once('close', (exitCode, signal) => { clearTimeout(timer); clearTimeout(killTimer); state.stop = () => {}; signalGroup(child, 'SIGKILL'); resolveStatus({ code: timedOut ? 124 : exitCode ?? 128, signal }); });
          });
          closeSync(fd);
          const result = parseResult(step.parse, read(join(out, step.log)));
          parsed.push(result);
          if (status.code || result.failed) { code = status.code || 1; error = timedOut ? 'timed out' : status.error || status.signal; }
          if (code) break;
        }
        if (interrupted) { code = 130; error = interrupted; }
        if (!code && job.after) await job.after();
        if (!code && job.reportBinaries) {
          const output = [];
          for (const name of ['felan', 'felan-daemon']) {
            const binary = join(out, name);
            output.push(`${name} ${statSync(binary).size} bytes links: ${execFileSync('otool', ['-L', binary], { encoding: 'utf8' }).trim().split('\n').slice(1).map(l => l.trim().split(' ')[0]).join(' ')}`);
          }
          output.push(execFileSync(join(out, 'felan'), ['--version'], { encoding: 'utf8' }).trim());
          writeFileSync(join(out, 'build-binaries.log'), output.join('\n') + '\n');
          parsed.push({ text: output.join('\n') });
        }
      } catch (e) { code = 1; error = e.message; }
      const result = { id: job.id, stage: job.stage, code, error, slot, duration: (Date.now() - started) / 1000, parsed };
      results.set(job.id, result);
      for (const lock of job.locks || []) locks.delete(lock);
      if (slot) usedSlots.delete(slot);
      comparisonStarts.delete(job.id);
      activeWeight -= jobWeight;
      releaseFiles(job.id);
      active.delete(job.id);
      onEvent({ type: 'end', job, result });
    })();
  };
  try {
    while (pending.size || active.size) {
      let wake;
      const ordered = [...pending.values()].sort((a, b) => (b.priority || 0) - (a.priority || 0) || rank(b.id) - rank(a.id) || a.id.localeCompare(b.id));
      for (const job of ordered) {
        const deps = job.deps || [];
        if (interrupted || !job.continueAfterFailure && deps.some(d => results.has(d) && results.get(d).code !== 0)) {
          pending.delete(job.id);
          const result = { id: job.id, stage: job.stage, code: interrupted ? 130 : 1, error: interrupted || 'dependency failed', duration: 0, parsed: [] };
          results.set(job.id, result); onEvent({ type: 'end', job, result }); continue;
        }
        if (deps.some(d => !results.has(d)) || (job.locks || []).some(l => locks.has(l))) continue;
        const slot = job.slot ? slots.find(s => !usedSlots.has(s)) : undefined;
        if (job.slot && !slot) continue;
        if (activeWeight + weight(job) > maxJobs) continue;
        if (counted(job)) {
          const gap = Math.max(-Infinity, ...comparisonStarts.values()) + startGapMs - Date.now();
          if (gap > 0) { wake = Math.min(wake ?? gap, gap); continue; }
        }
        if (lockDir) {
          const taken = takeFiles(job);
          if (!taken) { wake = Math.min(wake ?? 2000, 2000); continue; }
          files.set(job.id, taken);
        }
        pending.delete(job.id); start(job, slot);
      }
      const waits = [...active.values()].map(s => s.promise);
      if (wake !== undefined) waits.push(sleep(wake));
      if (waits.length) await Promise.race(waits);
      else if (pending.size) throw Error('No runnable job, check dependencies and slots');
    }
  } catch (e) {
    stop('SIGTERM');
    await Promise.allSettled([...active.values()].map(s => s.promise));
    throw e;
  } finally {
    for (const [signal, handler] of handlers) signalSource.off(signal, handler);
    for (const id of [...files.keys()]) releaseFiles(id);
  }
  return [...results.values()];
}

export const lockDirectory = '/tmp/felan-verify-locks';
// Fixed ports, the fixed roots of the command-line and ACP comparisons, and Docker are shared by every verification on
// the machine, so their locks are files. The other locks only order the jobs of one run.
export const machineWide = name => /^(?:port-\d+|cli|acp|docker)$/.test(name);

function lockHolder(path) {
  let pid;
  try { pid = JSON.parse(read(path)).pid; } catch { return ''; }
  try { process.kill(pid, 0); return ` (PID ${pid} is running)`; }
  catch (error) { return error.code === 'ESRCH' ? ` (PID ${pid} is not running; remove the file if no verification runs)` : ''; }
}

// A lock file is created exclusively and removed by its owner. A file left by a killed run is never taken over.
export function tryLock(path, info = {}) {
  let fd;
  try { fd = openSync(path, 'wx', 0o600); } catch (e) { if (e.code === 'EEXIST') return false; throw e; }
  try { writeFileSync(fd, JSON.stringify({ pid: process.pid, repo, ...info, started: new Date().toISOString() }) + '\n'); }
  finally { closeSync(fd); }
  return true;
}

const abandoned = path => lockHolder(path).includes('is not running');

// Two runs may overlap when their slots and output directories differ.
export function acquireRunLock(directory, slots, roots = slotRoots, out) {
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  if (out) mkdirSync(out, { recursive: true });
  const held = [];
  const release = () => { for (const path of held.splice(0)) rmSync(path, { force: true }); };
  try {
    for (const path of [...slots.map(slot => join(directory, `slot-${slot}.lock`)), ...(out ? [join(out, 'run.lock')] : [])]) {
      if (!tryLock(path, { slots })) throw Error(`Another verification holds ${path}${lockHolder(path)}; inspect it, this tool never removes an existing lock`);
      held.push(path);
    }
    for (const slot of slots) for (const root of roots(slot)) if (lstatSync(root, { throwIfNoEntry: false })) throw Error(`Refusing existing comparison root ${root}; it was not removed`);
  } catch (e) { release(); throw e; }
  return release;
}

export function assertNoPerformanceRuns(list = execFileSync('/bin/ps', ['-axww', '-o', 'pid=,command='], { encoding: 'utf8', maxBuffer: 16 << 20 })) {
  const active = list.split('\n').filter(line => /(?:perf-compare|client-perf)\/run\.mjs(?:\s|$)/.test(line));
  if (active.length) throw Error(`Refusing overlapping performance measurements. Existing processes:\n${active.join('\n')}`);
}

// Performance figures depend on load, so the perf tier also refuses comparisons that a unit runs on its own slot.
export function assertNoComparisonRuns(list = execFileSync('/bin/ps', ['-axww', '-o', 'pid=,command='], { encoding: 'utf8', maxBuffer: 16 << 20 }), self = process.pid) {
  const active = list.split('\n').filter(line => {
    const pid = Number(/^\s*(\d+)/.exec(line)?.[1]);
    return pid !== self && /migration\/(?:tools|session-cases|cli-cases|acp-cases)\/\S+\.(?:mjs|sh)(?:\s|$)|crates\/felan-daemon\/cases\/record-[\w-]+\.mjs/.test(line) && !/(?:verify\/run|perf-compare\/run|client-perf\/run)\.mjs/.test(line);
  });
  if (active.length) throw Error(`Refusing to measure performance while comparisons run:\n${active.join('\n')}`);
}

export async function main(argv = process.argv.slice(2)) {
  const started = Date.now();
  const { values, positionals } = parseArgs({ args: argv, allowPositionals: true, options: { out: { type: 'string' }, slots: { type: 'string' }, jobs: { type: 'string', default: '6' }, 'start-gap': { type: 'string', default: '5' }, since: { type: 'string', default: 'HEAD' }, stages: { type: 'string' }, 'dry-run': { type: 'boolean' }, 'shard-size': { type: 'string', default: '30' }, timeout: { type: 'string', default: '5400' } } });
  const tier = positionals[0];
  if (positionals.length !== 1 || !['fast', 'affected', 'full', 'perf'].includes(tier)) throw Error('Usage: node migration/tools/verify/run.mjs <fast|affected|full|perf> [--out DIR] [--stages tools,cli] [--dry-run]');
  // A unit that exports its comparison slot gets that slot and an output directory of its own by default.
  const unitSlot = compareSlot();
  const slots = parseSlots(values.slots ?? (unitSlot ? String(unitSlot) : '1-6'));
  const out = resolve(values.out ?? process.env.FELAN_VERIFY_OUT ?? (unitSlot ? `/tmp/felan-verify-slot${unitSlot}` : '/tmp/felan-verify'));
  for (const key of ['jobs', 'shard-size', 'timeout']) if (!/^[1-9]\d*$/.test(values[key]) || !Number.isSafeInteger(Number(values[key]))) throw Error(`--${key} must be a positive integer`);
  if (!/^\d{1,3}$/.test(values['start-gap'])) throw Error('--start-gap must be a whole number of seconds below 1000');
  const requested = values.stages?.split(',');
  if (requested?.some(s => !(tier === 'perf' ? ['perf'] : stages).includes(s))) throw Error(`Invalid stages for ${tier}: ${values.stages}`);
  // Every tier reads the original: the tests with the feature `migration`, the scenario lists and each comparison.
  assertOriginal();
  const paths = [...new Set([...git(['diff', '--name-only', '-z', values.since, '--']).toString().split('\0'), ...git(['ls-files', '--others', '--exclude-standard', '-z']).toString().split('\0')].filter(Boolean))];
  const metadata = JSON.parse(execFileSync('/opt/homebrew/bin/cargo', ['metadata', '--offline', '--locked', '--format-version', '1', '--no-deps'], { cwd: repo, env: { ...process.env, ...cargoEnv }, maxBuffer: 32 << 20 }));
  const graph = workspaceGraph(metadata), packages = changedCrates(paths, graph), selection = selectAffected(paths, graph), identity = treeIdentity();
  const all = tier === 'full' || (tier === 'affected' && selection.full);
  const tests = discoverTests();
  const changedTools = new Set(paths.map(p => /^migration\/tools\/([^/]+)\//.exec(p)?.[1] || (p.startsWith('packaging/') ? 'packaging' : '')).filter(Boolean));
  const tmux = requested ? requested.includes('tmux') : all || tier === 'affected' && (selection.daemon || selection.client || selection.stages.has('tmux'));
  const inventory = await createJobs({ out, identity, tests, graph, packages: all ? new Set(graph.keys()) : packages, fullStatic: all, tmux, shardSize: Number(values['shard-size']), listScenarios: async args => execFileSync('node', ['migration/tools/tui-compare/run.mjs', '--list', ...args], { cwd: repo, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, FELAN_COMPARE_SLOT: '' }, maxBuffer: 1 << 20 }).trim().split('\n').filter(Boolean) });
  const jobs = selectJobs(inventory, { tier, selection, changedTools, requested });
  const ids = new Set(jobs.map(j => j.id));
  console.log(`== head ${identity.head} Rust digest ${identity.digest} original ${pin().slice(0, 8)} tier ${tier} changed files ${paths.length}`);
  console.log(`== selected crates ${[...packages].sort().join(', ') || 'none'}; ${jobs.length} jobs; slots ${slots.join(',')}; comparisons at once ${values.jobs}, ${values['start-gap']} s apart`);
  if (values['dry-run']) console.log(`== cargo environment ${Object.entries(cargoEnv).map(([key, value]) => `${key}=${q(value)}`).join(' ')}`);
  if (tier === 'affected') console.log(`== affected selection ${selection.full ? 'full, an unmatched path changed' : `daemon=${selection.daemon} client=${selection.client} stages=${[...selection.stages]} hosts=${[...selection.hosts]} runners=${[...selection.runners]}`}`);
  if (values['dry-run']) {
    for (const job of jobs) {
      console.log(`${job.id}: stage=${job.stage} locks=${job.locks?.join(',') || 'none'} slots=${job.slot ? slots.join(',') : 'none'} deps=${job.deps.join(',') || (job.needsBinaries ? 'verified-binaries' : 'none')}`);
      for (const step of job.steps) console.log(`  ${Object.entries(job.env || {}).map(([k, v]) => `${k}=${q(v)}`).join(' ')} ${step.command} > ${join(out, step.log)}`);
    }
    return 0;
  }
  mkdirSync(out, { recursive: true });
  const release = acquireRunLock(lockDirectory, tier === 'perf' ? parseSlots('1-9') : slots, slotRoots, out);
  try {
    if (tier === 'perf') assertNoComparisonRuns();
    assertNoPerformanceRuns();
    if (!ids.has('build') && jobs.some(j => j.needsBinaries)) verifyBinaries(out, identity);
    let durations = {};
    try { durations = JSON.parse(read(join(out, 'durations.json'))); } catch {}
    const results = await runScheduler(jobs, { out, slots, lockDir: lockDirectory, maxJobs: Number(values.jobs), startGapMs: Number(values['start-gap']) * 1000, timeoutMs: Number(values.timeout) * 1000, durations,
      beforeJob: job => { if (job.needsBinaries) verifyBinaries(out, treeIdentity()); },
      onEvent: event => {
        if (event.type === 'start') console.log(`== ${new Date().toTimeString().slice(0, 8)} start ${event.job.id}${event.slot ? ` slot ${event.slot}` : ''}`);
        else {
          const r = event.result;
          console.log(`${new Date().toTimeString().slice(0, 8)} ${r.id} exit ${r.code} ${r.parsed.map(p => p.text).filter(Boolean).join(' ')}${r.error ? ` ${r.error}` : ''} duration ${r.duration.toFixed(2)}s load ${loadavg().map(n => n.toFixed(2)).join(' ')}`);
          if (event.job.id === 'format' && r.code === 0) console.log('FMT_OK');
        }
      } });
    for (const line of stageSummaries(jobs, results)) console.log(line);
    const failed = results.filter(r => r.code);
    for (const r of results) if (!r.code) durations[r.id] = r.duration;
    json(join(out, 'durations.json'), durations);
    json(join(out, 'summary.json'), { identity, original: pin(), tier, paths, wallSeconds: (Date.now() - started) / 1000, results });
    console.log(`== ${failed.length ? `failed: ${failed.map(r => `[${r.id}]`).join(' ')}` : 'all checks passed'}; wall time ${((Date.now() - started) / 1000).toFixed(2)}s`);
    return failed.length ? 1 : 0;
  } finally { release(); }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main().then(code => { process.exitCode = code; }).catch(error => { console.error(error.message); process.exitCode = 1; });
