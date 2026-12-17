import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { EventEmitter } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { compareSlot, slotRoots } from '../compare-slot.mjs';
import { acquireRunLock, assertNoComparisonRuns, machineWide, assertNoPerformanceRuns, changedCrates, closure, createJobs, jobEnvironment, matchesSelection, parseResult, parseSlots, runScheduler, selectAffected, selectJobs, stageSummaries, staticJobs, verifyBinaries, workspaceGraph } from './run.mjs';

const fixturePackages = [
  ['base', []], ['daemon-core', ['base']], ['dev-helper', []],
  ['felan-daemon-bin', ['daemon-core']], ['client-only', ['base']],
  ['felan-client', ['client-only']], ['felan-tui', ['felan-client']],
  ['felan-acp', ['felan-client']], ['felan-cli', ['felan-tui', 'felan-acp', 'felan-daemon-bin']],
  ['unused', []],
];
const metadata = {
  workspace_root: '/fixture', workspace_members: fixturePackages.map(([name]) => name),
  packages: fixturePackages.map(([name, dependencies]) => ({ id: name, name, manifest_path: `/fixture/crates/${name}/Cargo.toml`, features: name === 'daemon-core' ? { migration: [] } : {}, dependencies: [...dependencies.map(name => ({ name })), ...(name === 'daemon-core' ? [{ name: 'dev-helper', kind: 'dev' }] : [])] })),
};
const graph = workspaceGraph(metadata);
const scratch = t => {
  const root = mkdtempSync('/tmp/felan-verify-unit-');
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return root;
};
const inventory = () => createJobs({ out: '/tmp/verify-fixture', identity: { head: 'head', digest: 'digest' }, tests: ['migration/tools/verify/verify.test.mjs', 'migration/tools/cli-compare/compare.test.mjs', 'migration/tools/acp-compare/compare.test.mjs', 'packaging/launcher.test.mjs'], graph, tmux: true, listScenarios: async () => ['a', 'b', 'c'], shardSize: 2 });
const selected = async path => {
  const selection = selectAffected([path], graph);
  return { selection, jobs: (await inventory()).filter(job => matchesSelection(job, selection)) };
};

test('compareSlot accepts only empty or one digit and roots remain separate', () => {
  assert.equal(compareSlot({}), 0);
  assert.equal(compareSlot({ FELAN_COMPARE_SLOT: '' }), 0);
  for (let slot = 1; slot <= 9; slot++) assert.equal(compareSlot({ FELAN_COMPARE_SLOT: String(slot) }), slot);
  for (const value of ['0', '10', '01', '-1', '1.0', ' 1', 'a', '1\n']) assert.throws(() => compareSlot({ FELAN_COMPARE_SLOT: value }));
  assert.equal(new Set(Array.from({ length: 10 }, (_, n) => slotRoots(n)).flat()).size, 30);
  assert.deepEqual(parseSlots('7-9'), [7, 8, 9]);
  assert.deepEqual(parseSlots('1,3-4'), [1, 3, 4]);
  for (const value of ['', '0', '9-1', '10', '1,1', '1-3,2']) assert.throws(() => parseSlots(value));
});

test('metadata graph includes dev-dependencies in both closures', () => {
  assert(closure(graph, ['felan-daemon-bin']).has('dev-helper'));
  assert.deepEqual([...changedCrates(['crates/dev-helper/test.rs'], graph)].sort(), ['daemon-core', 'dev-helper', 'felan-cli', 'felan-daemon-bin']);
  assert.deepEqual([...changedCrates(['crates/client-only/src/lib.rs'], graph)].sort(), ['client-only', 'felan-acp', 'felan-cli', 'felan-client', 'felan-tui']);
  for (const path of ['Cargo.toml', 'Cargo.lock', 'clippy.toml', '.config/nextest.toml', 'contract/schema.json', 'migration/ORIGINAL']) assert.equal(changedCrates([path], graph).size, graph.size);
  assert.equal(changedCrates(['README.md'], graph).size, 0);
});

test('daemon dependencies select only the Rust daemon comparison sides', async () => {
  const { jobs, selection } = await selected('crates/daemon-core/src/lib.rs');
  assert.equal(selection.full, false);
  assert(jobs.some(j => j.id === 'session-rust-m1'));
  assert(jobs.some(j => j.id === 'extra-k45-rust'));
  assert(jobs.some(j => j.id === 'cli-rust'));
  assert(jobs.some(j => j.id === 'cli-ts-client-rust-daemon'));
  assert(jobs.some(j => j.id === 'acp-rust'));
  assert(jobs.some(j => j.id.startsWith('tmux-m1-own-')));
  assert(!jobs.some(j => j.daemon === 'ts'));
});

test('client crates and client-only dependencies select client comparisons on both daemons', async () => {
  for (const crate of ['felan-tui', 'felan-client', 'felan-acp', 'felan-cli', 'client-only']) {
    const { jobs } = await selected(`crates/${crate}/src/lib.rs`);
    for (const id of ['cli-ts', 'cli-rust', 'acp-ts', 'acp-rust', 'extra-restart-cli-ts-daemon', 'extra-restart-tui-rust-daemon', 'extra-acp-live-history-ts-client', 'extra-tui-history-root-ts-daemon', 'extra-tui-logs-own-daemon', 'extra-stale-client']) assert(jobs.some(j => j.id === id), `${crate}: ${id}`);
    assert(jobs.some(j => j.id.startsWith('tmux-m1-ts-')));
    assert(!jobs.some(j => j.id === 'cli-ts-client-rust-daemon'), `${crate}: the original's client does not change with a client crate`);
    if (crate !== 'felan-cli') assert(!jobs.some(j => j.stage === 'session'));
  }
});

test('a crate that the daemon and the client both reach selects both sides', async () => {
  const { jobs, selection } = await selected('crates/base/src/lib.rs');
  assert.equal(selection.full, false);
  for (const id of ['session-rust-m1', 'extra-k45-rust', 'cli-ts', 'acp-ts', 'extra-restart-cli-ts-daemon']) assert(jobs.some(j => j.id === id), id);
  assert(jobs.some(j => j.id.startsWith('tmux-m1-ts-')));
  assert(!jobs.some(j => j.id === 'session-ts-m1'));
});

test('the client closure includes felan-daemon but not the crates behind it', () => {
  const packages = [['engine', []], ['felan-protocol', []], ['felan-daemon', ['engine', 'felan-protocol']], ['felan-daemon-bin', ['felan-daemon']], ['felan-client', ['felan-daemon', 'felan-protocol']], ['felan-cli', ['felan-client', 'felan-daemon-bin']]];
  const own = workspaceGraph({ workspace_root: '/fixture', workspace_members: packages.map(([name]) => name), packages: packages.map(([name, deps]) => ({ id: name, name, manifest_path: `/fixture/crates/${name}/Cargo.toml`, features: {}, dependencies: deps.map(name => ({ name })) })) });
  const side = crate => { const s = selectAffected([`crates/${crate}/src/lib.rs`], own); return [s.daemon, s.client]; };
  assert.deepEqual(side('engine'), [true, false]);
  assert.deepEqual(side('felan-daemon'), [true, true]);
  assert.deepEqual(side('felan-protocol'), [true, true]);
  assert.deepEqual(side('felan-client'), [false, true]);
});

test('A change of the original and unmatched paths select full', () => {
  for (const path of ['migration/ORIGINAL', 'migration/tools/original/setup.mjs', 'apps/felan/src/main.ts', 'packages/agent-core/src/index.ts', 'unknown.file', 'migration/session-cases/unknown/record.mjs', 'Cargo.toml', 'Cargo.lock', 'clippy.toml', '.config/nextest.toml', 'contract/schema.json']) assert.equal(selectAffected([path], graph).full, true, path);
});

test('documentation-only changes select fast checks without comparisons', async () => {
  const { jobs, selection } = await selected('docs/rust/README.md');
  assert.equal(selection.full, false);
  assert.equal(jobs.length, 0);
  assert.deepEqual(staticJobs(changedCrates(['docs/rust/README.md'], graph), graph).map(j => j.id), ['format']);
});

test('host configs, reference directories and scenarios select the same host on both daemons', async () => {
  for (const path of ['migration/session-cases/host.k18.json', 'migration/session-cases/reference-k18/a/file.json', 'migration/session-cases/reference-k18/a/export.html', 'migration/session-cases/reference-k18/a/prompt.md', 'migration/session-cases/scenarios-k18/a.json']) {
    const { jobs } = await selected(path);
    assert.deepEqual(jobs.map(j => j.id), ['session-rust-k18', 'session-ts-k18', 'recorders']);
  }
  assert.equal((await selected('migration/session-cases/tui/host.k4.json')).jobs.filter(j => j.stage === 'session').length, 28);
  assert.equal((await selected('migration/session-cases/scenarios/s01.json')).jobs.length, 3);
});

test('case directories select each runner on both daemons', async () => {
  const { jobs } = await selected('migration/session-cases/k42/record.mjs');
  assert.deepEqual(jobs.map(j => j.id).sort(), ['extra-k42-lifecycle-rust', 'extra-k42-lifecycle-ts', 'extra-k42-rust', 'extra-k42-ts', 'recorders']);
  assert.equal((await selected('migration/session-cases/scenarios-packaged/antigravity/record.mjs')).jobs.length, 3);
});

for (const [path, expected, absent] of [
  ['migration/tools/session-compare/run.mjs', ['session', 'extra'], ['tmux', 'cli']],
  ['migration/tools/tui-compare/run.mjs', ['tmux', 'extra'], ['session', 'cli']],
  ['migration/tools/cli-compare/run.mjs', ['cli', 'extra'], ['session', 'acp']],
  ['migration/cli-cases/restart/run.mjs', ['cli', 'extra'], ['session', 'acp']],
  ['migration/tools/acp-compare/run.mjs', ['acp', 'extra'], ['session', 'cli']],
  ['migration/acp-cases/live-history/run.mjs', ['acp', 'extra'], ['session', 'cli']],
  ['migration/tools/linux-check/run.sh', ['linux'], ['extra', 'session']],
  ['packaging/pack.mjs', ['package'], ['extra', 'session']],
]) test(`affected selection for ${path}`, async () => {
  const { jobs, selection } = await selected(path);
  for (const stage of expected) assert(jobs.some(j => j.stage === stage), stage);
  for (const stage of absent) assert(!jobs.some(j => j.stage === stage), stage);
  if (path.startsWith('migration/tools/')) assert(selection.tools.has(path.split('/')[2]));
  if (path.startsWith('packaging/')) assert(selection.tools.has('packaging'));
});

test('daemon case runners and other tools have narrow selections', async () => {
  for (const name of ['session-directory', 'execution-pages']) assert((await selected(`crates/felan-daemon/cases/record-${name}.mjs`)).jobs.every(j => j.runner === name || j.id === 'recorders'));
  const { jobs, selection } = await selected('migration/tools/store-copy/canonical.mjs');
  assert.equal(jobs.length, 0);
  assert(selection.tools.has('store-copy'));
});

test('inventory preserves the serial checks and shards only listed tmux scenarios', async () => {
  const jobs = await inventory();
  assert.equal(jobs.filter(j => j.stage === 'session').length, 28);
  assert.equal(jobs.filter(j => j.stage === 'extra').length, 54);
  assert.equal(jobs.filter(j => j.stage === 'cli').length, 3);
  assert.equal(jobs.filter(j => j.stage === 'acp').length, 2);
  assert.equal(jobs.filter(j => j.stage === 'tmux').length, 12);
  for (const name of ['m1', 'k4', 'packaged']) for (const mode of ['ts', 'own']) {
    const shards = jobs.filter(j => j.id.startsWith(`tmux-${name}-${mode}-`));
    assert.equal(shards.length, 2);
    assert.match(shards[0].steps[0].command, /'--scenario' 'a' '--scenario' 'b'/);
    assert.match(shards[1].steps[0].command, /'--scenario' 'c'/);
  }
  const find = id => jobs.find(j => j.id === id);
  assert.deepEqual(find('linux').deps, []);
  assert.equal(find('linux').priority, 1);
  assert.equal(find('test-migration').comparisonWeight, 3);
  assert(jobs.filter(j => j.comparisonWeight).every(j => ['test-migration', 'recorders'].includes(j.id)));
  assert.deepEqual(find('session-rust-k18').locks, ['port-39179']);
  assert.deepEqual(find('session-ts-k9').locks, ['port-39179']);
  assert.deepEqual(find('session-ts-k16').locks, ['port-39180']);
  assert.deepEqual(find('session-ts-k8').locks, ['port-41081', 'port-41082']);
  assert.deepEqual(find('extra-restart-tui-ts-daemon').locks, ['cli']);
  assert.deepEqual(find('tools-migration-tools-cli-compare-compare.test.mjs').locks, ['tools', 'cli']);
  assert.deepEqual(find('tools-migration-tools-acp-compare-compare.test.mjs').locks, ['tools', 'acp']);
  assert.deepEqual(find('tls-probe-build').locks, ['cargo']);
  assert.deepEqual(find('package').locks, ['cargo']);
  for (const id of ['cli-ts', 'cli-rust', 'acp-ts', 'acp-rust']) assert.equal(find(id).comparison, true, id);
  assert.match(find('build').steps[0].command, /'nice' '-n' '10'/);
  assert.match(find('test-migration').steps[0].command, /'nextest' 'run' '--locked' '--workspace' '--features' 'migration' '--no-fail-fast'/);
  assert(!jobs.some(j => j.steps.some(s => /'cargo' 'test'/.test(s.command))));
});

test('recorders run in full and affected for manifest inputs, but never in fast by default', async () => {
  const jobs = await inventory();
  const manifest = JSON.parse(readFileSync(new URL('../recorders/manifest.json', import.meta.url)));
  const hasRecorders = (tier, path) => selectJobs(jobs, { tier, selection: selectAffected([path], graph) }).some(job => job.id === 'recorders');
  assert.equal(hasRecorders('full', 'docs/rust/README.md'), true);
  const paths = ['migration/ORIGINAL', 'migration/session-cases/reference/s01/server-frames.jsonl', 'migration/session-cases/README.md', 'migration/tools/recorders/run.mjs', 'migration/tools/recorders/manifest.json', 'migration/tools/recorders/README.md', ...manifest.recorders.flatMap(entry => [entry.script, ...entry.writes, ...entry.writes.filter(path => !path.split('/').at(-1).includes('.')).map(path => `${path}/nested/data.json`)]), ...manifest.supportScripts.map(entry => entry.script)];
  for (const path of paths) {
    assert.equal(hasRecorders('affected', path), true, path);
    assert.equal(hasRecorders('fast', path), false, path);
  }
  for (const path of ['crates/felan-client/src/socket.rs', 'migration/tools/store-copy/canonical.mjs', 'docs/rust/README.md']) assert.equal(hasRecorders('affected', path), false, path);
});

test('recorders take a slot, two budget units and the shared fixture port locks without a Rust build', async () => {
  const jobs = await inventory(), job = jobs.find(job => job.id === 'recorders');
  assert.equal(job.slot, true);
  assert.equal(job.comparisonWeight, 2);
  assert.equal(job.estimate, 180);
  assert.deepEqual(job.deps, []);
  assert.equal(job.needsBinaries, undefined);
  assert.match(job.steps[0].command, /'nice' '-n' '15' 'node' 'migration\/tools\/recorders\/run.mjs' '--jobs' '2' '--slot' "\$FELAN_COMPARE_SLOT"/);
  assert.equal(job.steps[0].parse, 'recorders');
  for (const port of [39179, 39180, 41081, 41082]) assert(job.locks.includes(`port-${port}`));
  const manifest = JSON.parse(readFileSync(new URL('../recorders/manifest.json', import.meta.url)));
  for (const resource of manifest.recorders.flatMap(entry => entry.resources).filter(resource => /^port:\d+$/.test(resource))) assert(job.locks.includes(resource.replace(':', '-')));
});

test('fast uses only selected packages and declared migration features', () => {
  const jobs = staticJobs(new Set(['daemon-core', 'base']), graph);
  const migration = jobs.find(j => j.id === 'test-migration').steps[0].command;
  const plain = jobs.find(j => j.id === 'test').steps[0].command;
  assert.match(migration, /'-p' 'daemon-core' '--features' 'migration'/);
  assert(!migration.includes("'-p' 'base'"));
  assert.match(plain, /'-p' 'base' '--no-fail-fast'/);
  assert(!plain.includes('--features'));
  assert(!migration.includes('--workspace'));
  assert(!jobs.some(j => j.steps.some(s => s.command.includes('--test-threads'))));
  assert(!jobs.some(j => j.id === 'clippy'));
  assert.equal(staticJobs(new Set(['base']), graph).filter(j => j.id.startsWith('test')).length, 1);
  assert.equal(staticJobs(new Set(['daemon-core']), graph).filter(j => j.id.startsWith('test')).length, 1);
  assert(jobs.filter(j => j.id.startsWith('test')).every(j => j.comparisonWeight === 3));
});

test('explicit stages override path selection and require verified binaries when build is omitted', async () => {
  const jobs = await inventory(), selection = selectAffected(['migration/tools/verify/run.mjs'], graph);
  const fast = selectJobs(jobs, { tier: 'fast', selection, changedTools: new Set(['verify']), requested: ['tools'] });
  assert(fast.some(j => j.testFile === 'migration/tools/verify/verify.test.mjs'));
  assert(fast.some(j => j.id === 'tools-live-process-rust'));
  assert.equal(selectJobs(jobs, { tier: 'affected', selection, requested: ['cli'] }).length, 3);
  const affected = selectJobs(jobs, { tier: 'affected', selection: selectAffected(['crates/daemon-core/src/lib.rs'], graph) });
  assert(affected.some(j => j.id === 'build'));
  const explicit = selectJobs(jobs, { tier: 'full', selection, requested: ['cli'] });
  assert.equal(explicit.length, 3);
  assert(explicit.every(j => !j.deps.length && j.needsBinaries));
  assert(selectJobs(jobs, { tier: 'perf', selection }).every(j => j.stage === 'perf'));
});

test('fast and affected select changed tool tests and run them after the Rust checks', async () => {
  const jobs = await inventory();
  for (const tier of ['fast', 'affected']) for (const tool of ['verify', 'cli-compare', 'acp-compare', 'packaging']) {
    const path = tool === 'packaging' ? 'packaging/pack.mjs' : `migration/tools/${tool}/run.mjs`;
    const selected = selectJobs(jobs, { tier, selection: selectAffected([path], graph), changedTools: new Set([tool]) });
    const tests = selected.filter(j => j.testFile);
    assert.equal(tests.length, 1, `${tier} ${tool}`);
    assert(tests[0].testFile.startsWith(tool === 'packaging' ? 'packaging/' : `migration/tools/${tool}/`));
    assert(tests[0].deps.includes('format'));
    assert.equal(tests[0].continueAfterFailure, true);
    if (tier === 'fast') assert(!selected.some(j => j.needsBinaries));
  }
  const docs = selectJobs(jobs, { tier: 'affected', selection: selectAffected(['docs/guide.md'], graph) });
  assert(docs.every(j => j.stage === 'static' || j.id === 'home-directory-count'));
  const fallback = selectJobs(jobs, { tier: 'affected', selection: selectAffected(['unknown.file'], graph) });
  assert.equal(fallback.length, jobs.filter(j => j.stage !== 'perf').length);
});

test('tmux shards lock the web and MCP ports only when their scenarios bind them', async () => {
  const jobs = await createJobs({ out: '/tmp/verify-fixture', identity: { head: 'head' }, tests: [], graph, shardSize: 1, listScenarios: async () => ['startup', 'k8-mcp', 'k8-web-fetch', 'm3-web-search'] });
  for (const mode of ['ts', 'own']) {
    const locks = shard => jobs.find(j => j.id === `tmux-packaged-${mode}-${shard}`).locks;
    assert.deepEqual(locks(1), []);
    assert.deepEqual(locks(2), ['port-41082']);
    assert.deepEqual(locks(3), ['port-41081']);
    assert.deepEqual(locks(4), ['port-41081']);
  }
});

test('the informational home-directory count accepts zero matches', async t => {
  const root = scratch(t), bin = join(root, 'bin');
  mkdirSync(bin);
  writeFileSync(join(bin, 'scutil'), '#!/bin/sh\necho verify-unit-machine\n', { mode: 0o755 });
  writeFileSync(join(root, 'public.txt'), 'public\n');
  const env = { ...process.env, GIT_CONFIG_NOSYSTEM: '1', GIT_CONFIG_GLOBAL: '/dev/null', PATH: `${bin}:${process.env.PATH}` };
  for (const args of [['init', '-q'], ['add', 'public.txt']]) execFileSync('/usr/bin/git', args, { cwd: root, env });
  const jobs = await inventory();
  const output = execFileSync('/bin/bash', ['-o', 'pipefail', '-c', jobs.find(j => j.id === 'home-directory-count').steps[0].command], { cwd: root, env, encoding: 'utf8' });
  assert.equal(output.trim(), '0');
});

test('tool tests take a comparison slot, because some of them create fixture roots', async () => {
  for (const job of (await inventory()).filter(j => j.testFile)) assert.equal(job.slot, true, job.id);
});

test('jobs drop comparison variables of the caller and keep their own', () => {
  const base = { PATH: '/bin', FELAN_COMPARE_ONLY: 'one', FELAN_COMPARE_HOST: 'k7', FELAN_COMPARE_SLOT: '3', FELAN_TUI_RUST_DAEMON: 'self', PI_OFFLINE: '1', FELAN_LINUX_CHECK_WIP: 'felan-tui' };
  const env = jobEnvironment({ env: { FELAN_COMPARE_HOST: 'k18', PI_OFFLINE: '1' } }, 5, base);
  assert.equal(env.PATH, '/bin');
  assert.equal(env.FELAN_LINUX_CHECK_WIP, 'felan-tui');
  assert.equal(env.FELAN_COMPARE_HOST, 'k18');
  assert.equal(env.PI_OFFLINE, '1');
  assert.equal(env.FELAN_COMPARE_SLOT, '5');
  for (const name of ['FELAN_COMPARE_ONLY', 'FELAN_TUI_RUST_DAEMON']) assert(!(name in env), name);
  assert(!('FELAN_COMPARE_SLOT' in jobEnvironment({ env: {} }, undefined, base)));
});

test('the perf tier refuses comparisons that run beside it', () => {
  assertNoComparisonRuns('123 node migration/tools/verify/run.mjs perf\n124 node migration/tools/perf-compare/run.mjs\n', 0);
  assertNoComparisonRuns('125 node migration/tools/session-compare/run.mjs compare --daemon ts\n', 125);
  for (const line of ['126 node migration/tools/session-compare/run.mjs compare --daemon ts', '127 node migration/session-cases/k45/record.mjs compare ts', '128 node migration/tools/tui-compare/run.mjs --clients ts,rust', '129 /bin/bash migration/tools/linux-check/run.sh all', '130 node crates/felan-daemon/cases/record-session-directory.mjs compare'])
    assert.throws(() => assertNoComparisonRuns(`${line}\n`, 0), /Refusing to measure performance/, line);
});

test('performance guard refuses standalone measurements before outputs are removed', () => {
  assertNoPerformanceRuns('123 node migration/tools/verify/run.mjs perf\n');
  assert.throws(() => assertNoPerformanceRuns('123 node migration/tools/perf-compare/run.mjs --out verify\n'), /Refusing overlapping performance/);
  assert.throws(() => assertNoPerformanceRuns('124 node migration/tools/client-perf/run.mjs\n'), /Refusing overlapping performance/);
});

test('parsers preserve counts and reject TAP output without a zero failure count', () => {
  assert.deepEqual(parseResult('matched', 'a matched\nb matched\n'), { text: 'matched 2', matched: 2 });
  assert.deepEqual(parseResult('tmux', 'PASS a\nFAIL b\nPASS c\n'), { text: 'PASS 2 FAIL 1', pass: 2, fail: 1 });
  assert.equal(parseResult('tap', '# pass 2\n# fail 0\n# skipped 1\n').failed, false);
  assert.equal(parseResult('tap', '# pass 2\n').failed, true);
  assert.equal(parseResult('tap', '# fail 1\n').failed, true);
  const cancelled = parseResult('tap', '# pass 8\n# fail 0\n# cancelled 1\n# skipped 0\n');
  assert.equal(cancelled.failed, true);
  assert.equal(cancelled.text, '# pass 8 # fail 0 # cancelled 1 # skipped 0');
});

test('recorder summaries print every class and reject failures or missing counts', () => {
  const summary = counts => `Summary ${JSON.stringify(counts)}, wall 180.000s\n`;
  const counts = { reproduces: 171, 'run-values': 5, 'needs-input': 0, differs: 0, failed: 0 };
  assert.deepEqual(parseResult('recorders', summary(counts)), { text: 'reproduces 171 run-values 5 needs-input 0 differs 0 failed 0', failed: false });
  assert.equal(parseResult('recorders', summary({ ...counts, differs: 1 })).failed, true);
  assert.equal(parseResult('recorders', summary({ ...counts, failed: 1 })).failed, true);
  assert.equal(parseResult('recorders', summary({ reproduces: 171 })).failed, true);
  assert.equal(parseResult('recorders', summary({ ...counts, reproduces: -1 })).failed, true);
  assert.equal(parseResult('recorders', 'interrupted').failed, true);
  assert.equal(parseResult('recorders', 'Summary {broken}, wall 1.000s').failed, true);
});

test('a recorder exit of one fails the verification job even with a passing summary', async t => {
  const job = fake('recorders', { steps: [{ command: `echo 'Summary {"reproduces":171,"run-values":5,"needs-input":0,"differs":0,"failed":0}, wall 180.000s'; exit 1`, log: 'recorders.log', parse: 'recorders' }] });
  const [result] = await runScheduler([job], { out: scratch(t), slots: [6] });
  assert.equal(result.code, 1);
  assert.equal(result.parsed[0].failed, false);
});

test('nextest counts come only from the last nextest summary', () => {
  const passed = parseResult('nextest', 'test result: ok. 1 passed; 0 failed\nSummary [ 121.188s] 970 tests run: 970 passed (1 slow), 8 skipped\n');
  assert.deepEqual(passed, { text: 'passed 970 failed 0 skipped 8', counts: { passed: 970, failed: 0, skipped: 8 }, failed: false });
  const failed = parseResult('nextest', 'Summary [ 1.000s] 1 tests run: 1 passed\nSummary [ 153.771s] 970 tests run: 969 passed (1 slow), 1 failed, 8 skipped\ntest result: FAILED. 0 passed; 1 failed\n');
  assert.deepEqual(failed, { text: 'passed 969 failed 1 skipped 8', counts: { passed: 969, failed: 1, skipped: 8 }, failed: true });
  assert.equal(parseResult('nextest', 'error: compilation failed').failed, true);
});

test('stage summaries sum split static jobs, session matches and tmux shards', () => {
  const result = (id, stage, parsed, code = 0) => ({ id, stage, parsed: [parsed], code });
  const results = [
    result('test-migration', 'static', parseResult('nextest', 'Summary [ 1s] 5 tests run: 4 passed, 1 failed, 2 skipped')),
    result('test', 'static', parseResult('nextest', 'Summary [ 1s] 3 tests run: 3 passed')),
    result('session-rust-m1', 'session', parseResult('matched', 'a matched\nb matched\n')),
    result('session-ts-m1', 'session', parseResult('matched', 'a matched\n')),
    result('tmux-m1-own-1', 'tmux', parseResult('tmux', 'PASS a\n')),
    result('tmux-m1-own-2', 'tmux', parseResult('tmux', 'PASS b\nFAIL c\n'), 1),
    result('extra-k45-ts', 'extra', {}, 1),
  ];
  assert.deepEqual(stageSummaries([{ stage: 'session', daemon: 'rust' }, { stage: 'session', daemon: 'ts' }, { stage: 'extra' }], results), [
    'static tests passed 7 failed 1 skipped 2', 'rust daemon total matched 2', 'ts daemon total matched 1',
    'tmux m1, rust client, own daemon: PASS 2 FAIL 1', 'cases with their own runner: 1 failed',
  ]);
});

const fake = (id, properties = {}) => ({ id, stage: 'fake', deps: [], locks: [], steps: [{ command: 'sleep 0.05; echo done', log: `${id}.log` }], ...properties });

test('jobs pin the cargo subprocess executable and retain the offline build environment', async t => {
  const out = scratch(t);
  const results = await runScheduler([fake('environment', { steps: [{ command: 'printf "%s\\n" "$CARGO" "$CARGO_INCREMENTAL" "$CARGO_PROFILE_DEV_DEBUG" "$CARGO_NET_OFFLINE"', log: 'env.log' }] })], { out, slots: [7] });
  assert.equal(results[0].code, 0);
  assert.equal(readFileSync(join(out, 'env.log'), 'utf8'), '/opt/homebrew/bin/cargo\n0\n0\ntrue\n');
});

test('scheduler respects dependencies, exclusive locks, slots, and the concurrency limit', async t => {
  const out = scratch(t), held = new Set(), occupied = new Set(), completed = new Set();
  let peak = 0;
  const jobs = [fake('build', { locks: ['cargo'] }), fake('a', { slot: true, locks: ['port'], deps: ['build'] }), fake('b', { slot: true, locks: ['port'], deps: ['build'] }), fake('c', { slot: true, deps: ['build'] }), fake('d', { slot: true, deps: ['build'] }), fake('lint', { locks: ['cargo'] })];
  const results = await runScheduler(jobs, { out, slots: [7, 8, 9], maxJobs: 2, onEvent: event => {
    if (event.type === 'start') {
      for (const d of event.job.deps) assert(completed.has(d));
      for (const lock of event.job.locks) { assert(!held.has(lock)); held.add(lock); }
      if (event.slot) { assert(!occupied.has(event.slot)); occupied.add(event.slot); peak = Math.max(peak, occupied.size); assert(occupied.size <= 2); }
    } else {
      completed.add(event.job.id);
      for (const lock of event.job.locks) held.delete(lock);
      occupied.delete(event.result.slot);
    }
  } });
  assert.equal(results.length, jobs.length);
  assert(results.every(r => r.code === 0));
  assert.equal(peak, 2);
});

test('CLI and ACP jobs count as comparisons, and comparisons start the configured gap apart', async t => {
  const starts = [];
  let running = 0, peak = 0;
  const jobs = [fake('cli', { comparison: true, steps: [{ command: 'sleep 0.3', log: 'cli.log' }] }), fake('a', { slot: true, steps: [{ command: 'sleep 0.3', log: 'a.log' }] }), fake('b', { slot: true, steps: [{ command: 'sleep 0.3', log: 'b.log' }] }), fake('lint', { locks: ['cargo'] })];
  await runScheduler(jobs, { out: scratch(t), slots: [7, 8, 9], maxJobs: 2, startGapMs: 150, onEvent: e => {
    if (!e.job.slot && !e.job.comparison) return;
    if (e.type === 'start') { starts.push(Date.now()); peak = Math.max(peak, ++running); } else running--;
  } });
  assert.equal(peak, 2);
  assert.equal(starts.length, 3);
  for (let i = 1; i < starts.length; i++) assert(starts[i] - starts[i - 1] >= 140, `starts ${starts.join(',')}`);
});

for (const code of [0, 7]) test(`Rust tests reserve comparison capacity and release it after exit ${code}`, async t => {
  const out = scratch(t), jobs = await inventory();
  const suite = Promise.withResolvers(), linux = Promise.withResolvers(), comparisons = Promise.withResolvers();
  const checkpoints = new Map([3, 6].map(n => [n, Promise.withResolvers()]));
  const linuxEnded = Promise.withResolvers();
  const starts = [], ends = [], active = new Map();
  let runningComparisons = 0;
  const heavy = id => fake(id, { comparisonWeight: jobs.find(j => j.id === id).comparisonWeight, priority: 1, steps: [{ command: `exit ${id === 'test-migration' ? code : 0}`, log: `${id}.log` }] });
  const work = [heavy('test-migration'), heavy('linux'), ...Array.from({ length: 6 }, (_, i) => fake(`compare-${i}`, { ...(i % 2 ? { comparison: true } : { slot: true }), steps: [{ command: 'true', log: `compare-${i}.log` }] }))];
  const running = runScheduler(work, { out, slots: [7, 8, 9], maxJobs: 6,
    beforeJob: job => job.id === 'test-migration' ? suite.promise : job.id === 'linux' ? linux.promise : comparisons.promise,
    onEvent: e => {
      const comparison = Boolean(e.job.slot || e.job.comparison);
      if (e.type === 'start') {
        starts.push(e.job.id);
        active.set(e.job.id, e.job.comparisonWeight || Number(comparison));
        assert([...active.values()].reduce((a, b) => a + b, 0) <= 6, `over budget: ${[...active.keys()]}`);
        if (comparison) checkpoints.get(++runningComparisons)?.resolve();
      } else {
        ends.push(e.job.id);
        active.delete(e.job.id);
        if (comparison) runningComparisons--;
        if (e.job.id === 'linux') linuxEnded.resolve();
      }
    },
  });
  try {
    await checkpoints.get(3).promise;
    assert.deepEqual(starts, ['linux', 'test-migration', 'compare-0', 'compare-1', 'compare-2']);
    linux.resolve();
    await linuxEnded.promise;
    assert(!ends.includes('test-migration'));
    assert.equal(runningComparisons, 3);
    suite.resolve();
    await checkpoints.get(6).promise;
    assert(ends.includes('test-migration'));
    assert.deepEqual(starts.slice(2), Array.from({ length: 6 }, (_, i) => `compare-${i}`));
  } finally {
    suite.resolve(); linux.resolve(); comparisons.resolve();
    await running;
  }
  const results = await running;
  assert.equal(results.length, 8);
  assert.equal(results.find(r => r.id === 'test-migration').code, code);
  assert(results.filter(r => r.id !== 'test-migration').every(r => r.code === 0));
  assert(results.every(r => Object.keys(r).join(',') === 'id,stage,code,error,slot,duration,parsed'));
});

test('a budget smaller than a heavy job weight still makes progress', async t => {
  for (const maxJobs of [1, 2]) {
    const active = new Map();
    const jobs = [fake('linux', { comparisonWeight: 1, priority: 1 }), fake('test', { comparisonWeight: 3 }), fake('cli', { comparison: true }), fake('session', { slot: true })];
    const results = await runScheduler(jobs, { out: scratch(t), slots: [7], maxJobs, onEvent: e => {
      if (e.type === 'start') active.set(e.job.id, Math.min(maxJobs, e.job.comparisonWeight || 1));
      else active.delete(e.job.id);
      assert([...active.values()].reduce((a, b) => a + b, 0) <= maxJobs);
    } });
    assert.equal(results.length, jobs.length);
    assert(results.every(r => r.code === 0));
  }
});

test('a comparison that already ended does not hold back the next start', async t => {
  const starts = {};
  const jobs = [fake('quick', { slot: true, steps: [{ command: 'true', log: 'quick.log' }] }), fake('next', { slot: true, steps: [{ command: 'true', log: 'next.log' }] })];
  const begun = Date.now();
  await runScheduler(jobs, { out: scratch(t), slots: [7, 8], maxJobs: 2, startGapMs: 5000, durations: { quick: 2, next: 1 }, onEvent: e => { if (e.type === 'start') starts[e.job.id] = Date.now() - begun; } });
  assert(starts.next < 4000, `next started after ${starts.next} ms`);
});

test('scheduler reports failures and supports completion-only ordering', async t => {
  const results = await runScheduler([fake('bad', { steps: [{ command: 'echo failure; exit 7', log: 'bad.log' }] }), fake('blocked', { deps: ['bad'] }), fake('continue', { deps: ['bad'], continueAfterFailure: true }), fake('ok')], { out: scratch(t), slots: [7] });
  assert.equal(results.find(r => r.id === 'bad').code, 7);
  assert.equal(results.find(r => r.id === 'blocked').error, 'dependency failed');
  assert.equal(results.find(r => r.id === 'ok').code, 0);
  assert.equal(results.find(r => r.id === 'continue').code, 0);
});

test('scheduler starts Linux first and uses previous durations for the remaining jobs', async t => {
  const starts = [];
  const jobs = [fake('short', { slot: true }), fake('long', { slot: true }), fake('linux', { priority: 1, slot: true })];
  await runScheduler(jobs, { out: scratch(t), slots: [7], durations: { short: 1, long: 100 }, onEvent: e => { if (e.type === 'start') starts.push(e.job.id); } });
  assert.deepEqual(starts, ['linux', 'long', 'short']);
});

test('a job that others wait for starts before a longer job that nothing waits for', async t => {
  const starts = [];
  const jobs = [fake('build', { locks: ['cargo'] }), fake('package', { locks: ['cargo'] }), fake('compare', { slot: true, deps: ['build'] })];
  await runScheduler(jobs, { out: scratch(t), slots: [7], durations: { build: 1, package: 130, compare: 260 }, onEvent: e => { if (e.type === 'start') starts.push(e.job.id); } });
  assert.equal(starts[0], 'build');
  assert.equal(starts.length, 3);
});

function assertGone(pid) {
  try { const state = execFileSync('/bin/ps', ['-o', 'stat=', '-p', String(pid)], { encoding: 'utf8' }).trim(); assert(!state || state.startsWith('Z'), `Process ${pid} still runs with state ${state}`); }
  catch (error) { if (error.status !== 1) throw error; }
}

test('timeout kills the process group, including a child that ignores SIGTERM', async t => {
  const out = scratch(t), pid = join(out, 'pid');
  const results = await runScheduler([fake('hang', { timeoutMs: 2000, steps: [{ command: `trap '' TERM; sleep 60 & echo $! > '${pid}'; wait`, log: 'hang.log' }] })], { out, slots: [7], graceMs: 100 });
  assert.equal(results[0].code, 124);
  assert.equal(results[0].error, 'timed out');
  assertGone(Number(readFileSync(pid, 'utf8')));
});

for (const signal of ['SIGINT', 'SIGTERM']) test(`${signal} fails a job even when it handles the signal with exit zero`, async t => {
  const out = scratch(t), signals = new EventEmitter(), pid = join(out, 'pid');
  const running = runScheduler([fake('first', { slot: true, steps: [{ command: `trap 'exit 0' INT TERM; sleep 60 & echo $! > '${pid}'; wait`, log: 'first.log' }] }), fake('second', { slot: true })], { out, slots: [7], signalSource: signals, graceMs: 100 });
  const end = Date.now() + 10000;
  while (!existsSync(pid)) { assert(Date.now() < end, 'The fixture did not start'); await sleep(20); }
  signals.emit(signal);
  const results = await running;
  assert(results.every(r => r.code !== 0));
  assert.equal(results.find(r => r.id === 'first').code, 130);
  assert.equal(results.find(r => r.id === 'first').error, signal);
  assert.equal(results.find(r => r.id === 'second').error, signal);
  assertGone(Number(readFileSync(pid, 'utf8')));
  assert.equal(signals.listenerCount(signal), 0);
});

test('run locks are per slot and per output directory, and refuse existing roots without deleting them', t => {
  const dir = scratch(t), out = join(dir, 'out'), root = join(dir, 'root');
  mkdirSync(out);
  const first = acquireRunLock(join(dir, 'locks'), [7, 8], () => [], out);
  assert.throws(() => acquireRunLock(join(dir, 'locks'), [8, 9], () => []), new RegExp(`slot-8\\.lock \\(PID ${process.pid} is running\\)`));
  assert.throws(() => acquireRunLock(join(dir, 'locks'), [9], () => [], out), /out\/run\.lock/);
  assert(!existsSync(join(dir, 'locks', 'slot-9.lock')), 'a refused run keeps no lock');
  const second = acquireRunLock(join(dir, 'locks'), [9], () => [], join(dir, 'other'));
  second(); first();
  for (const name of ['slot-7.lock', 'slot-8.lock']) assert(!existsSync(join(dir, 'locks', name)));
  writeFileSync(join(dir, 'locks', 'slot-7.lock'), JSON.stringify({ pid: 2 ** 22 + 7 }));
  assert.throws(() => acquireRunLock(join(dir, 'locks'), [7], () => []), /is not running; remove the file if no verification runs/);
  assert(existsSync(join(dir, 'locks', 'slot-7.lock')));
  mkdirSync(root);
  assert.throws(() => acquireRunLock(join(dir, 'locks'), [8], () => [root]), /Refusing existing comparison root/);
  assert(existsSync(root));
  assert(!existsSync(join(dir, 'locks', 'slot-8.lock')));
});

test('machine-wide locks are files that a second run waits for, and in-process locks are not', async t => {
  const dir = scratch(t), lockDir = join(dir, 'locks'), spans = {};
  mkdirSync(lockDir);
  const job = (id, locks) => fake(id, { locks, steps: [{ command: 'sleep 0.4', log: `${id}.log` }] });
  const record = run => e => { const key = `${run}:${e.job.id}`; if (e.type === 'start') spans[key] = [Date.now()]; else spans[key].push(Date.now()); };
  await Promise.all([
    runScheduler([job('a', ['port-39179', 'tools'])], { out: dir, slots: [7], lockDir, onEvent: record('one') }),
    runScheduler([job('b', ['port-39179', 'tools'])], { out: dir, slots: [8], lockDir, onEvent: record('two') }),
  ]);
  const [a, b] = [spans['one:a'], spans['two:b']];
  assert(a[1] <= b[0] || b[1] <= a[0], `the port lock was held twice: ${JSON.stringify(spans)}`);
  assert.deepEqual(readdirSync(lockDir), []);
  writeFileSync(join(lockDir, 'cli.lock'), JSON.stringify({ pid: 2 ** 22 + 7 }));
  await assert.rejects(runScheduler([job('c', ['cli'])], { out: dir, slots: [7], lockDir }), /cli\.lock .*is not running/);
  assert(['port-39179', 'port-41081', 'cli', 'acp', 'docker'].every(machineWide));
  assert(!['tools', 'cargo', 'port'].some(machineWide));
});

test('binary provenance checks HEAD, dirty source digest and binary bytes', t => {
  const out = scratch(t), identity = { head: 'abc', digest: 'dirty' }, binaries = {};
  for (const name of ['felan', 'felan-daemon']) { writeFileSync(join(out, name), name); binaries[name] = createHash('sha256').update(name).digest('hex'); }
  writeFileSync(join(out, 'built-from'), JSON.stringify({ ...identity, binaries }));
  verifyBinaries(out, identity);
  assert.throws(() => verifyBinaries(out, { ...identity, digest: 'other' }), /do not match/);
  assert.throws(() => verifyBinaries(out, { ...identity, head: 'other' }), /do not match/);
  writeFileSync(join(out, 'felan'), 'different');
  assert.throws(() => verifyBinaries(out, identity), /Binary digest mismatch/);
});
