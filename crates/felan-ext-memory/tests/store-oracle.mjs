import { access, mkdir, mkdtemp, readFile, readdir, rename, rm, stat, symlink, writeFile } from 'node:fs/promises';
import { dirname, join, relative } from 'node:path';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';

const pkg = new URL('../../../original/packages/ext-memory/dist/', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/', import.meta.url);
try { await access(new URL('index.js', core)); await access(new URL('local/store.js', pkg)); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory or agent-core dist is absent');
  process.exit(77);
}

const root = await mkdtemp('/tmp/felan-memory-store-');
try {
  for (const [key, dir] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(root, dir);
    await mkdir(process.env[key]);
  }
  const { HostAgentRuntime } = await import(new URL('index.js', core));
  const { LocalMemoryStore } = await import(new URL('local/store.js', pkg));
  const { hydrateMemoryDirectory } = await import(new URL('local/hydration.js', pkg));
  const { acquireLocalMemoryLease } = await import(new URL('local/lease.js', pkg));
  const { memoryArtifactFingerprint } = await import(new URL('index.js', pkg));
  const artifact = { version: 1, files: [
    { path: 'summary.md', content: 'Durable project preference.' },
    { path: 'index.md', content: '# Memory index\n\n## How to use this memory\n\n## Memory map\n- [Workflow](.memory/pages/workflows/index.md)\n' },
    { path: 'pages/workflows/index.md', content: '# workflows index\n- [Workflow](workflow.md) — Durable workflow.\n' },
    { path: 'pages/workflows/workflow.md', content: '# Workflow\n\n## Sources\n- session:session-1\n' },
  ] };
  const checkpoint = (sessionId, leaf) => ({
    sessionId, sessionFile: `/sessions/${sessionId}.jsonl`, leafId: leaf === 0 ? null : `leaf-${leaf}`,
    transcriptDigest: String(leaf).repeat(64),
  });
  const record = (id = 'session-1', leaf = 1) => ['record', id, leaf];
  const input = [record(), ['snapshot', 8], ['lease']];
  const attempt = [...input, ['begin', 'run-1']];
  const control = update => JSON.stringify({ version: 1, generation: 0, consecutiveFailures: 0, updatedAt: '2026-03-04', ...update });
  const cases = [
    ['metadata unchanged and private', [['metadata-stat'], ['init'], ['metadata-unchanged']]],
    ['metadata missing with active writer', [['lease'], ['metadata', null], ['init'], record(), ['verify']]],
    ...['{invalid', '{"version":2}', '{"version":1,"canonicalRoot":"/different"}', 'oversized']
      .map(value => [`repairs metadata ${value}`, [['lease'], ['metadata', value], ['init'], ['verify']]]),
    ['metadata atomic failure and retry', [['metadata', null], ['fail-move', 'project.json'], ['init'], ['metadata-read'], record(), ['init']]],
    ['idempotence, null leaves, sorted and filtered snapshot', [record('10'), record('2', 0), record('10'), record('10', 2), ['snapshot', 8], ['snapshot', 1], ['snapshot', 8, '2'], ['updates'], ['updates', '10']]],
    ['numeric keys are ordered before the next reader parses state', [record('10'), record('2')]],
    ['legacy cursor fields and order survive publication', [record(), ['legacy-checkpoint'], ['snapshot', 8], ['lease'], ['begin', 'preserve'], ['commit', 'active'], ['finish', 'success']]],
    ['drop matching checkpoint and fence released lease', [...input, record('session-2', 2), ['drop', ['session-1', 1], ['session-2', 1]], record(), ['release'], ['drop', ['session-2', 2]]]],
    ['drop after a previous drop keeps key order', [...input, ['drop', ['session-1', 1]], record('session-2'), ['drop', ['session-2', 1]], record('session-1', 2)]],
    ['reset eligibility changes during persistence', [['reset', true]]],
    ['semantically broken memory stays readable', [['broken-current'], ['snapshot', 8], ['project']]],
    ['publish and acknowledge processed checkpoints', [...input, ['commit'], ['updates']]],
    ['recorded newer cursor survives publication', [...input, record('session-1', 2), ['commit'], ['updates']]],
    ['compare and swap checks canonical fingerprint', [...input, ['replace-current'], ['commit'], ['dump'], ['release'], ['init']]],
    ['compare and swap checks state fingerprint', [...input, ['change-state-fingerprint'], ['commit']]],
    ['legacy publication must not acknowledge pending cursors', [...input, ['journal', 'legacy', 'new-output'], record('session-1', 2), ['release'], ['init']]],
    ['legacy recovery restores previous if current is absent', [...input, ['journal', 'legacy', 'missing-current'], ['release'], ['init']]],
    ['rollback after state write failure', [...attempt, ['fail-move', 'state.json'], ['commit', 'active']]],
    ['finalization failure leaves durable publication evidence', [...attempt, ['fail-move', 'control.json'], ['commit', 'active'], ['dump'], ['release'], ['lease'], ['reconcile']]],
    ['reset before recovery preserves canonical publication and newer input', [...attempt, ['fail-move', 'control.json'], ['commit', 'active'], ['reset'], record('session-1', 2), ['release'], ['lease'], ['reconcile']]],
    ...['cancel', 'reset', 'cancel-active'].map(action => [`durable acknowledgement means success on ${action} without a lease`, [...attempt, ['finish', 'failure'], ['begin', 'run-2', true], ['fail-move', 'control.json'], ['commit', 'active'], [action], ['verify'], ['release'], ['lease'], ['reconcile']]]),
    ['interrupted failure update and idempotent reconciliation', [...attempt, ['fail-move', 'control.json'], ['finish', 'failure'], ['dump'], ['release'], ['lease'], ['reconcile'], ['reconcile']]],
    ['interrupted success outcome retains proof', [...attempt, ['commit', 'active'], ['fail-move', 'control.json'], ['finish', 'success'], ['dump'], ['release'], ['lease'], ['reconcile'], ['reconcile']]],
    ['lease lost after replacement rolls back', [...input, ['lose-lease-on-replace'], ['commit']]],
    ['unchanged output recovery survives cleanup failure', [...attempt, ['journal', 'unchanged', 'new-output'], ['release'], ['fail-cleanup'], ['init'], ['dump'], ['init']]],
    ['unchanged output is only successful after acknowledgement', [...attempt, ['journal', 'unchanged', 'staged'], ['release'], ['lease'], ['reconcile'], ['begin', 'unchanged-commit'], ['commit', 'active', 'unchanged'], ['release'], ['lease'], ['reconcile']]],
    ['prepared recovery restores previous directory', [...input, ['journal', 'prepared', 'missing-current'], ['release'], ['init']]],
    ['unacknowledged publication is rolled back on recovery', [...input, ['journal', 'published', 'new-output'], ['release'], ['init']]],
    ...['{malformed', '{"version":2}', '{"version":1,"pending":{}}']
      .map(value => [`preserves invalid state ${value}`, [['state', value], ['init-invalid-state']]]),
    ...['{malformed', '{"version":3}', '{"version":1}']
      .map(value => [`preserves invalid journal ${value}`, [['raw-journal', value], ['init']]]),
    ['symlinked transaction does not touch its target', [['replace-current'], ['symlink-transaction'], ['init']]],
    ['FIFO journal is rejected without opening it', [['fifo-journal'], ['init']]],
    ['missing control is recreated privately without rewriting state', [record(), ['control', null], ['init'], ['control-mode']]],
    ...['{invalid', control({ version: 2 }), control({ consecutiveFailures: 3 }), control({ generation: -1 }), control({ consecutiveFailures: 1, nextRetryAt: 'never' }), control({ lastDisabledRunId: '../run' }), 'oversized']
      .map(value => [`preserves malformed control ${value}`, [...input, ['control', value], ['read-control'], ['init'], ['begin', 'run-1'], ['reconcile'], ['reset']]]),
    ...['generation', 'empty', 'duplicate', 'deadline', 'cursor'].map(field => [`invalid active control ${field}`, [...attempt, ['invalid-active', field], ['read-control']]]),
    ['leased writer prevents initialization with current missing', [...attempt, ['journal', 'prepared', 'missing-current'], ['init'], ['dump'], ['release'], ['init']]],
    ['leased writer prevents initialization from blessing unacknowledged output', [...attempt, ['journal', 'published', 'new-output'], ['init'], ['dump'], ['reset'], ['release'], ['lease'], ['reconcile']]],
    ['staged and replaced prepared journals are reconciled', [...attempt, ['journal', 'prepared', 'staged'], ['release'], ['lease'], ['reconcile'], ['begin', 'new-run'], ['journal', 'prepared', 'new-output'], record('session-1', 2), ['release'], ['lease'], ['reconcile']]],
    ['late failure after durable publication is success', [...attempt, ['finish', 'failure'], ['begin', 'publish', true], ['commit', 'active'], ['finish', 'failure']]],
    ['a manifest alone cannot prove publication', [...attempt, ['manifest', false], ['release'], ['lease'], ['reconcile']]],
    ['acknowledgement plus canonical bytes proves success without active publication flag', [...attempt, ['commit', 'active'], ['manifest', true], ['strip-publication'], ['release'], ['lease'], ['reconcile']]],
    ['cancelled and contended work does not advance failures', [['snapshot', 8], ['lease'], ['contend'], ['begin', 'empty'], record(), ['snapshot', 8], ['begin', 'failed'], ['finish', 'failure'], ['begin', 'cancelled', true], ['cancel']]],
    ['exact backoff survives reopening and duplicate outcomes do not charge', [...attempt, ['finish', 'failure'], ['finish', 'failure'], ['release'], ['init'], ['lease'], ['begin', 'early', false, null, 54], ['begin', 'second', false, null, 54], ['finish', 'failure', 53], ['begin', 'early-again', false, null, 351], ['begin', 'third', false, null, 351], ['finish', 'failure', 350], ['release'], ['init', 349], ['lease'], ['begin', 'still-disabled', true, null, 347]]],
    ['exclusive ownership and identity are mandatory to publish', [...attempt, ['begin', 'overlap'], ['commit'], ['commit', 'wrong'], ['release'], ['commit', 'active'], ['finish', 'failure']]],
    ['three failures block automatic work until a generation reset', [...attempt, ['finish', 'failure'], ['begin', 'too-early'], ['begin', 'run-2', true], ['finish', 'failure'], ['begin', 'run-3', true], ['finish', 'failure'], ['begin', 'disabled', true], ['commit'], ['reset'], ['begin', 'run-4']]],
    ['success without durable publish rejected and cancellation fences commit', [...attempt, ['finish', 'success'], ['cancel-active'], ['commit', 'active']]],
    ['reconciliation preserves live attempts and cancels expired ones', [...attempt, ['reconcile'], ['reconcile', 3600], ['cancel-active']]],
    ['attempt rejects stale input and changed canonical base', [...input, record('session-1', 2), ['begin', 'stale'], ['replace-current'], ['begin', 'changed']]],
    ['attempt input must match publication input', [...attempt, record('session-1', 2), ['snapshot', 8], ['commit', 'active']]],
    ['invalid attempt deadline does not write control', [...input, ['begin', 'run-1', false, '2026-03-03T00:00:00.000Z']]],
  ];
  const initialTime = Date.parse('2026-03-04T05:06:06.001Z');
  const records = [];
  for (const [index, [name, steps]] of cases.entries()) {
    if (name.startsWith('FIFO') && process.platform === 'win32') continue;
    const directory = join(root, String(index));
    const agent = join(directory, 'agent');
    const workspace = join(directory, 'workspace');
    await mkdir(workspace, { recursive: true });
    const host = new HostAgentRuntime(workspace, { pathAccess: 'host', sessionStorageRoot: join(directory, 'sessions'), agentStorageRoot: agent });
    let moveFault, removeFault, loseLease, lease, snapshot, active, originalStat;
    const tokens = [];
    const runtimeFiles = new Proxy(host.files, { get(files, key) {
      if (key === 'move') return async (source, target) => {
        if (target === moveFault) { moveFault = undefined; throw new Error('Injected atomic-write failure'); }
        await files.move(source, target);
        if (loseLease && target === store.currentDirectory) {
          loseLease = false;
          await rm(join(store.projectDirectory, `writer.owner.${lease.token}.json`));
        }
      };
      const value = Reflect.get(files, key);
      return typeof value === 'function' ? value.bind(files) : value;
    } });
    const runtime = new Proxy(host, { get(target, key) {
      if (key === 'files') return runtimeFiles;
      if (key === 'remove') return async (path, options) => {
        if (path === removeFault) { removeFault = undefined; throw new Error('Injected recovery cleanup failure'); }
        return target.remove(path, options);
      };
      const value = Reflect.get(target, key);
      return typeof value === 'function' ? value.bind(target) : value;
    } });
    const environment = { runtime };
    const store = new LocalMemoryStore(environment, agent, { canonicalRoot: workspace, key: '1'.repeat(64) });
    const metadata = join(store.projectDirectory, 'project.json');
    const transaction = join(store.stagingDirectory, 'run-fixture');
    const normalize = value => {
      let json = JSON.stringify(value ?? null);
      for (const [i, token] of tokens.entries()) json = json.replaceAll(token, `<lease-${i}>`);
      return JSON.parse(json.replaceAll(directory, '<case>'));
    };
    const read = async path => readFile(path, 'utf8').then(text => text.length > 64 * 1024 ? { sha256: createHash('sha256').update(text).digest('hex') } : text, error => { if (error.code !== 'ENOENT') throw error; return null; });
    const tree = async (path, base = path) => {
      const entries = {};
      for (const item of (await readdir(path, { withFileTypes: true })).sort((a, b) => a.name < b.name ? -1 : 1)) {
        const child = join(path, item.name);
        if (item.isDirectory()) Object.assign(entries, await tree(child, base));
        else entries[relative(base, child)] = item.isFile() ? await readFile(child, 'utf8') : item.isSymbolicLink() ? '<symlink>' : '<other>';
      }
      return entries;
    };
    const dump = async () => ({
      state: await read(store.statePath), control: await read(store.controlPath), project: await read(metadata),
      current: await access(store.currentDirectory).then(() => tree(store.currentDirectory), () => null),
      staging: await Promise.all((await readdir(store.stagingDirectory, { withFileTypes: true })).map(async d => d.isDirectory() ? {
        journal: (await tree(join(store.stagingDirectory, d.name)))['commit.json'] ?? null,
        files: await tree(join(store.stagingDirectory, d.name)),
      } : '<symlink>')),
      external: await access(join(directory, 'external')).then(() => tree(join(directory, 'external')), () => null),
      runs: await access(join(store.projectDirectory, 'runs')).then(() => tree(join(store.projectDirectory, 'runs')), () => null),
      metadataFiles: (await readdir(store.projectDirectory)).filter(f => f.startsWith('project.json')).sort(),
    });
    await store.initialize(initialTime);
    const actual = [];
    try {
      for (const [i, [op, ...args]] of steps.entries()) {
        const now = initialTime + (i + 1) * 1000;
        let result;
        const repositoryArtifact = async (copy, path, replace = false) => hydrateMemoryDirectory(environment, copy, path, { replace });
        try {
          switch (op) {
            case 'record': {
              const iso = Date.prototype.toISOString;
              const at = new Date(now).toISOString();
              try { Date.prototype.toISOString = () => at; result = await store.recordCheckpoint(checkpoint(...args)); }
              finally { Date.prototype.toISOString = iso; }
              break;
            }
            case 'init': await store.initialize(now + (args[0] ?? 0) * 1000); break;
            case 'init-invalid-state':
              try { await store.initialize(now); result = 'unexpected success'; }
              catch { result = 'rejected'; }
              break;
            case 'lease': lease = await acquireLocalMemoryLease(environment, store.projectDirectory); if (!lease) throw new Error('Fixture lease unavailable'); tokens.push(lease.token); break;
            case 'release': await lease.release(); break;
            case 'contend': { const other = await acquireLocalMemoryLease(environment, store.projectDirectory); result = Boolean(other); await other?.release(); break; }
            case 'verify': result = await lease.verify(); break;
            case 'snapshot': snapshot = await store.processingSnapshot(args[0], cp => !args[1] || cp.sessionId === args[1]); result = snapshot; break;
            case 'updates': result = await store.pendingAcceptedUpdates(cp => !args[0] || cp.sessionId === args[0]); break;
            case 'drop': result = await store.dropCheckpoints(lease, args.map(pair => ({ checkpoint: checkpoint(...pair), reason: 'source_unavailable' })), now); break;
            case 'begin': result = await store.beginAttempt(lease, { runId: args[0], baseFingerprint: snapshot.fingerprint, checkpoints: snapshot.checkpoints, bypassRetryAt: args[1], deadlineAt: args[2] ?? undefined }, now + (args[3] ?? 0) * 1000); if (result) active = result; break;
            case 'finish': result = await store.finishAttempt(lease, active, { status: args[0], reason: 'failed' }, now + (args[1] ?? 0) * 1000); break;
            case 'reconcile': result = await store.reconcileAbandonedAttempt(lease, now + (args[0] ?? 0) * 1000); break;
            case 'reset': { let checks = 0; result = await store.resetProjectControl(now, () => !args[0] || ++checks === 1); break; }
            case 'cancel': result = await store.finishAttempt(undefined, active, { status: 'cancelled' }, now); break;
            case 'cancel-active': result = await store.cancelActiveAttempt(now); break;
            case 'commit': {
              const iso = Date.prototype.toISOString;
              const at = new Date(now).toISOString();
              // Only the wall clock read for publication has no explicit timestamp parameter.
              try { Date.prototype.toISOString = () => at; result = await store.commit(lease, snapshot.fingerprint, args[1] === 'unchanged' ? snapshot.artifact : artifact, snapshot.checkpoints, args[0] ? { runId: args[0] === 'wrong' ? 'wrong' : active.runId, generation: active.generation } : undefined); }
              finally { Date.prototype.toISOString = iso; }
              break;
            }
            case 'project': { const projection = await store.projectTo(join(directory, 'sessions')); result = { projection, files: await tree(projection.memoryPath) }; break; }
            case 'metadata': if (args[0] === null) await rm(metadata); else await writeFile(metadata, args[0] === 'oversized' ? 'x'.repeat(65 * 1024) : args[0]); break;
            case 'metadata-read': result = await read(metadata); break;
            case 'metadata-stat': { originalStat = await stat(metadata); result = originalStat.mode & 0o777; break; }
            case 'metadata-unchanged': { const after = await stat(metadata); result = after.ino === originalStat.ino && after.mtimeMs === originalStat.mtimeMs; break; }
            case 'fail-move': moveFault = join(store.projectDirectory, args[0]); break;
            case 'fail-cleanup': removeFault = transaction; break;
            case 'lose-lease-on-replace': loseLease = true; break;
            case 'replace-current': await repositoryArtifact(artifact, store.currentDirectory, true); break;
            case 'broken-current': {
              await writeFile(join(store.currentDirectory, 'summary.md'), '[Missing](pages/workflows/missing.md)');
              await writeFile(join(store.currentDirectory, 'index.md'), '# Incomplete index');
              const badPage = join(store.currentDirectory, 'pages/workflows/release.md');
              await mkdir(dirname(badPage), { recursive: true });
              await writeFile(badPage, '# Release without navigation or provenance');
              break;
            }
            case 'change-state-fingerprint': await writeFile(store.statePath, JSON.stringify({ ...await store.readState(), memoryFingerprint: '0'.repeat(64) })); break;
            case 'state': await writeFile(store.statePath, args[0]); break;
            case 'legacy-checkpoint': {
              const state = await store.readState();
              const entry = state.pending['session-1'];
              state.pending['session-1'] = { recordedAt: entry.recordedAt, legacy: 'keep', checkpoint: { old: true, ...entry.checkpoint } };
              await writeFile(store.statePath, JSON.stringify(state));
              break;
            }
            case 'control': if (args[0] === null) await rm(store.controlPath); else await writeFile(store.controlPath, args[0] === 'oversized' ? control({ extra: 'x'.repeat(64 * 1024) }) : args[0]); break;
            case 'control-mode': result = (await stat(store.controlPath)).mode & 0o777; break;
            case 'read-control': result = await store.readControl(); break;
            case 'invalid-active': {
              const c = await store.readControl();
              const updates = { generation: { generation: 9 }, empty: { checkpoints: [] }, duplicate: { checkpoints: [...active.checkpoints, ...active.checkpoints] }, deadline: { deadlineAt: active.startedAt }, cursor: { checkpoints: [{}] } };
              await writeFile(store.controlPath, JSON.stringify({ ...c, activeAttempt: { ...active, ...updates[args[0]] } }));
              break;
            }
            case 'strip-publication': await writeFile(store.controlPath, JSON.stringify({ ...await store.readControl(), activeAttempt: active })); break;
            case 'manifest': {
              const path = join(store.projectDirectory, 'runs', active.runId);
              await mkdir(path, { recursive: true });
              await writeFile(join(path, 'manifest.json'), JSON.stringify({ version: 1, kind: 'memory', phase: 'publish', sessionId: active.runId, projectKey: store.project.key, startedAt: active.startedAt, baseFingerprint: active.baseFingerprint, outputFingerprint: args[0] ? memoryArtifactFingerprint(artifact) : active.baseFingerprint, checkpoints: active.checkpoints.map(entry => entry.checkpoint) }));
              break;
            }
            case 'raw-journal': await mkdir(transaction); await writeFile(join(transaction, 'commit.json'), args[0]); break;
            case 'fifo-journal': await mkdir(transaction); execFileSync('mkfifo', [join(transaction, 'commit.json')]); break;
            case 'symlink-transaction': {
              const path = join(directory, 'external');
              await mkdir(path);
              await writeFile(join(path, 'sentinel.txt'), 'outside storage');
              await symlink(path, transaction, 'dir');
              break;
            }
            case 'journal': {
              const [phase, arrangement] = args;
              const output = phase === 'unchanged' ? snapshot.artifact : artifact;
              const fingerprint = memoryArtifactFingerprint(output);
              const journal = phase === 'legacy' ? { version: 1, baseFingerprint: snapshot.fingerprint, fingerprint, processed: ['session-1'] } : {
                version: 2, phase: phase === 'unchanged' ? 'published' : phase, baseFingerprint: snapshot.fingerprint,
                fingerprint, checkpoints: snapshot.checkpoints,
              };
              await mkdir(transaction);
              await repositoryArtifact(output, join(transaction, 'memory'));
              await writeFile(join(transaction, 'commit.json'), JSON.stringify(journal));
              if (arrangement !== 'staged') await rename(store.currentDirectory, join(transaction, 'previous'));
              if (arrangement === 'new-output') await rename(join(transaction, 'memory'), store.currentDirectory);
              break;
            }
            case 'dump': result = await dump(); break;
            default: throw new Error(`Unknown fixture operation: ${op}`);
          }
        } catch (error) { result = { error: error.message }; }
        actual.push(normalize(result));
      }
      records.push({ name, steps, actual, files: normalize(await dump()) });
    } finally { await lease?.release(); }
  }
  const data = JSON.stringify({ artifact, cases: records }, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(new URL('store.json', import.meta.url), data);
  else process.stdout.write(data);
} finally { await rm(root, { force: true, recursive: true }); }
