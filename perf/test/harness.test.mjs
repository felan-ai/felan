import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { join } from 'node:path';
import { snapshot, transcript, restoreSizes, sizedPiTranscript } from '../fixtures.mjs';
import { context, Skip, quantiles, HERE, ROOT, dependency } from '../lib.mjs';
import { createIsolation, cleanupIsolation } from '../isolation.mjs';
import { SQLITE_CASES } from '../bench-daemon.mjs';
import { writeSizedCorpus } from '../bench-history.mjs';
import { groupCensus, modulePackage } from '../census.mjs';
import { groupPhases } from '../phase-report.mjs';
import { groupAllocations } from '../heap-report.mjs';

test('fixtures are deterministic, varied, and exactly 5 MiB', () => {
  assert.deepEqual(snapshot(), snapshot());
  assert.notDeepEqual(transcript(1, 1), transcript(1, 2));
  assert.equal(Buffer.byteLength(JSON.stringify(snapshot({ large: true }))), 5 * 1024 * 1024);
  const text = JSON.stringify(transcript());
  for (const value of ['中文', '🐈', 'tool_call', 'tool_result', 'thinking']) assert.ok(text.includes(value));
});
test('restore fixtures have deterministic exact sizes and four-message Pi turns', () => {
  assert.deepEqual(restoreSizes(true), [307200, 307200, 307200, 307200, 2097152, 10485760]);
  assert.deepEqual(restoreSizes(false), [...Array(16).fill(307200), ...Array(6).fill(2097152), ...Array(2).fill(10485760), 31457280]);
  for (const bytes of new Set(restoreSizes(false))) {
    const options = { id: 'perf-restore-0', cwd: '/tmp/perf-project', bytes };
    const fixture = sizedPiTranscript(options);
    assert.equal(fixture.jsonl, sizedPiTranscript(options).jsonl);
    assert.equal(Buffer.byteLength(fixture.jsonl), bytes);
    const [header, ...entries] = fixture.jsonl.trimEnd().split('\n').map(line => JSON.parse(line));
    assert.equal(header.version, 3); assert.equal(header.type, 'session');
    assert.equal(header.id, options.id); assert.equal(header.cwd, options.cwd);
    assert.equal(entries.length, fixture.entries);
    let toolBytes = 0;
    for (let i = 0; i < entries.length; i++) {
      assert.equal(entries[i].parentId, i ? entries[i - 1].id : null);
      assert.equal(entries[i].message.role, ['user', 'assistant', 'toolResult', 'assistant'][i % 4]);
      if (i % 4 === 1) assert.deepEqual(entries[i].message.content.map(part => part.type), ['thinking', 'toolCall']);
      if (i % 4 === 2) {
        assert.equal(entries[i].message.toolCallId, entries[i - 1].message.content[1].id);
        toolBytes += Buffer.byteLength(JSON.stringify(entries[i]));
      }
    }
    assert.ok(toolBytes > bytes * 0.8, 'Tool results must carry most of the transcript bytes');
  }
  assert.throws(() => sizedPiTranscript({ id: 'small', cwd: '/tmp', bytes: 1 }), /smaller/);
});
test('restore corpus uses the isolated daemon agent directory and discoverable Pi layout', async () => {
  const isolation = createIsolation();
  try {
    const rows = writeSizedCorpus(join(isolation.runtime, 'agent'), isolation.env.PROBE_CWD, restoreSizes(true));
    for (const row of rows) {
      assert.ok(row.path.startsWith(join(isolation.runtime, 'agent', 'sessions', `--${row.cwd.slice(1).replaceAll('/', '-')}--`) + '/'));
      const source = readFileSync(row.path);
      assert.equal(source.length, row.bytes);
      const header = JSON.parse(source.toString('utf8').split('\n', 1)[0]);
      assert.equal(header.id, row.id); assert.equal(header.cwd, row.cwd);
    }
  } finally { await cleanupIsolation(isolation); }
});
test('module census groups packages, deduplicates loads, and cuts off at hello', () => {
  const urls = ['file:///repo/node_modules/.pnpm/typebox@1.2.0/node_modules/typebox/index.js',
    'file:///repo/node_modules/.pnpm/typebox@1.1.0/node_modules/typebox/index.js',
    'file:///repo/node_modules/.pnpm/@sinclair+typebox@0.34.0/node_modules/@sinclair/typebox/index.js'];
  const entries = urls.map((url, i) => ({ url, bytes: 100 + i, at: 1 }));
  entries.push({ ...entries[0], at: 2 }, { url: 'node:fs', bytes: 999, at: 0 },
    { url: 'file:///repo/node_modules/late/index.js', bytes: 999, at: 20 },
    { url: 'file:///repo/felan/apps/daemon/dist/daemon-host.js', bytes: 40, at: 3 });
  const census = groupCensus(entries, 10);
  assert.equal(census.modules, 4); assert.equal(census.bytes, 343);
  assert.deepEqual(census.typeboxVersions, ['@sinclair/typebox@0.34.0', 'typebox@1.1.0', 'typebox@1.2.0']);
  assert.deepEqual(census.packages[0], { package: 'typebox', modules: 2, bytes: 201 });
  assert.equal(modulePackage('file:///root/node_modules/@scope/name/lib/index.js'), '@scope/name');
  assert.equal(modulePackage('<repo>/packages/agent-core/dist/index.js'), '<repo>/packages/agent-core');
});
test('profile reports attribute sanitized frames and clip the CPU window', () => {
  const frame = (functionName, url = '', lineNumber = 0) => ({ functionName, url, lineNumber, columnNumber: 0, scriptId: '1' });
  const profile = { nodes: [{ id: 1, callFrame: frame('(root)'), children: [2, 3] },
    { id: 2, callFrame: frame(''), children: [4] }, { id: 3, callFrame: frame('(garbage collector)') },
    { id: 4, callFrame: frame('', 'file://<repo>/packages/agent-core/dist/index.js') }], samples: [4, 3], timeDeltas: [1000, 1000] };
  const phases = groupPhases(profile, 1.5);
  assert.equal(phases.busy, 1.5);
  assert.equal(phases.categories.get('garbage collection'), 0.5);
  assert.equal(phases.packages.get('<repo>/packages/agent-core'), 1);
  assert.ok(phases.categories.has('module compile'));
  const allocations = groupAllocations({ head: { callFrame: frame('(root)'), selfSize: 0, children: [
    { callFrame: frame('allocate', 'file://<repo>/apps/daemon/dist/index.js'), selfSize: 8192, children: [] }] } });
  assert.equal(allocations.total, 8192);
  assert.equal(allocations.packages.get('<repo>/apps/daemon'), 8192);
});
test('daemon metrics preload ignores clients and only instruments an isolated daemon', async () => {
  const isolation = createIsolation();
  try {
    const env = { ...isolation.env, PERF_DAEMON_PROBE: isolation.root };
    const args = ['--import', new URL('../daemon-metrics-preload.mjs', import.meta.url).href, '-e', 'console.log("ok")'];
    const client = spawnSync(process.execPath, args, { env, encoding: 'utf8', timeout: 10000 });
    assert.equal(client.status, 0, client.stderr);
    assert.equal(existsSync(join(isolation.root, 'ready.json')), false);
    const daemon = spawnSync(process.execPath, [...args, '/daemon-host.js', isolation.runtime], { env, encoding: 'utf8', timeout: 10000 });
    assert.equal(daemon.status, 0, daemon.stderr);
    const ready = JSON.parse(readFileSync(join(isolation.root, 'ready.json'), 'utf8'));
    assert.ok(ready.pid > 0); assert.ok(Number.isFinite(ready.timeOrigin));
  } finally { await cleanupIsolation(isolation); }
});
test('per-case failures and skips do not stop later metrics', async () => {
  const rows = []; const ctx = context(true, rows);
  await ctx.case('failed', () => { throw new Error('fixture failed'); });
  await ctx.case('skipped', () => { throw new Skip('optional'); });
  await ctx.case('ok', () => ctx.samples('sample', [3, 1, 2]));
  assert.deepEqual(rows.map(row => row.status), ['fail', 'skip', 'ok']);
  assert.equal(rows[2].value, 2);
  assert.throws(() => quantiles([]));
  assert.throws(() => ctx.value('invalid', NaN));
});
test('SQLite case names include the exact shipped control-store pragmas', () => {
  assert.deepEqual(SQLITE_CASES.map(([label]) => label), ['FULL-fullfsync', 'FULL', 'NORMAL', 'shipped']);
  const source = readFileSync(join(ROOT, 'apps/daemon/src/daemon/persistence.ts'), 'utf8');
  const sync = source.match(/\?\s*'(PRAGMA synchronous = [^']+)'/)?.[1];
  const template = source.match(/return `(PRAGMA journal_mode = WAL; \$\{sync\}; PRAGMA busy_timeout = \d+)`;/)?.[1];
  assert.ok(sync && template, 'Default control-store pragmas must be available for comparison');
  const pragmas = template.replace('${sync}', sync);
  const normalize = sql => sql.split(';').map(statement => statement.replace(/\s/g, '').toLowerCase()).filter(Boolean).sort();
  assert.deepEqual(normalize(SQLITE_CASES.find(([label]) => label === 'shipped')[1]), normalize(pragmas));
});
test('isolated environment has no ambient credentials and cleans its tree', async () => {
  const isolation = createIsolation();
  try {
    const child = spawnSync(process.execPath, ['-e', 'console.log(JSON.stringify(process.env))'], { env: isolation.env, encoding: 'utf8' });
    assert.equal(child.status, 0);
    const env = JSON.parse(child.stdout);
    assert.equal(env.HOME, isolation.root);
    assert.equal(env.PROBE_RUNTIME, isolation.runtime);
    for (const name of ['OPENAI_API_KEY', 'ANTHROPIC_API_KEY', 'NODE_OPTIONS']) assert.equal(env[name], undefined);
    for (const name of ['HOME', 'TMPDIR', 'FELAN_AGENT_DIR', 'PI_CODING_AGENT_DIR', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR']) assert.ok(env[name].startsWith(isolation.root));
  } finally { await cleanupIsolation(isolation); }
  assert.equal(existsSync(isolation.root), false);
  for (const status of [0, 7]) {
    const child = spawnSync(join(ROOT, 'scripts/test-isolated.sh'), [process.execPath, '-e',
      'process.stdout.write(process.env.HOME); process.exit(Number(process.argv[1]));', String(status)],
    { cwd: ROOT, encoding: 'utf8' });
    assert.equal(child.status, status, child.stderr);
    assert.match(child.stdout, /^\/tmp\/fth\.[^/]+$/u);
    assert.equal(existsSync(child.stdout), false);
  }
});
test('cleanup refuses unrelated paths', async () => {
  await assert.rejects(cleanupIsolation({ root: '/tmp/not-owned', runtime: '/tmp/not-owned/rt' }), /Refusing cleanup/);
});
test('cleanup stops a provider carrying this run runtime', async () => {
  const isolation = createIsolation();
  const child = spawn(process.execPath, [join(HERE, 'fake-provider.mjs'), '--runtime', isolation.runtime], { env: isolation.env, stdio: ['ignore', 'pipe', 'pipe'] });
  const exited = once(child, 'exit');
  try {
    await Promise.race([once(child.stdout, 'data', { signal: AbortSignal.timeout(5_000) }), exited.then(() => { throw new Error('Provider failed to start'); })]);
  } finally { await cleanupIsolation(isolation); }
  await exited;
  assert.equal(existsSync(isolation.root), false);
});
test('dependency lookup reports an unavailable optional dependency', async () => {
  await assert.rejects(dependency('@felan-perf/nonexistent'), Skip);
});
test('fsync instrumentation updates named ESM built-in imports', async () => {
  const isolation = createIsolation();
  const log = join(isolation.root, 'commits.jsonl');
  try {
    const code = `import { openSync, fsyncSync, closeSync } from 'node:fs';
      await import(${JSON.stringify(new URL('../count-commits.mjs', import.meta.url).href)});
      const fd = openSync(process.env.HOME + '/file', 'w'); fsyncSync(fd); closeSync(fd);`;
    const child = spawnSync(process.execPath, ['--input-type=module', '-e', code, '/daemon-host.js'], { env: { ...isolation.env, COMMIT_LOG: log }, encoding: 'utf8' });
    assert.equal(child.status, 0, child.stderr);
    assert.equal(JSON.parse(readFileSync(log, 'utf8').trim()).kind, 'fsync');
  } finally { await cleanupIsolation(isolation); }
});
test('cleanup escalates an unresponsive owned daemon before removing its runtime', async () => {
  const isolation = createIsolation();
  const code = `const fs = require('node:fs');
    process.on('SIGTERM', () => console.log('term-root-present=' + fs.existsSync(process.env.HOME)));
    setInterval(() => {}, 1000); console.log('ready');`;
  const child = spawn(process.execPath, ['-e', code, '--', '/daemon-host.js', isolation.runtime], { env: isolation.env, stdio: ['ignore', 'pipe', 'ignore'] });
  const exited = once(child, 'exit');
  let output = '';
  child.stdout.on('data', data => { output += data; });
  try {
    await Promise.race([once(child.stdout, 'data', { signal: AbortSignal.timeout(5_000) }), exited.then(() => { throw new Error('Daemon failed to start'); })]);
  } finally { await cleanupIsolation(isolation); }
  await exited;
  assert.equal(child.signalCode, 'SIGKILL');
  assert.match(output, /term-root-present=true/);
  assert.equal(existsSync(isolation.root), false);
});
