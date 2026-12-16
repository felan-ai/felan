import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { access, mkdir, mkdtemp, readFile, readdir, realpath, rm, stat, symlink, writeFile } from 'node:fs/promises';
import { join, relative } from 'node:path';

const projectModule = new URL('../../../original/packages/ext-memory/dist/local/project.js', import.meta.url);
const coreModule = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const output = new URL('project.json', import.meta.url);
try { await Promise.all([access(projectModule), access(coreModule)]); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory or agent-core dist is absent');
  process.exit(77);
}
const temporary = await mkdtemp('/tmp/felan-memory-project-');
try {
  const root = await realpath(temporary);
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(root, name);
    await mkdir(process.env[key]);
  }
  const { HostAgentRuntime } = await import(coreModule);
  const { acquireLocalMemoryLease } = await import(new URL('lease.js', projectModule));
  const { discoverLocalMemoryProjects, localMemoryProjectDirectory, resolveLocalMemoryProject } = await import(projectModule);
  const agentDir = process.env.FELAN_AGENT_DIR;
  const runtime = new HostAgentRuntime(root, { pathAccess: 'host', sessionStorageRoot: join(root, 'session'), agentStorageRoot: agentDir });
  const environment = { runtime };
  const discover = () => discoverLocalMemoryProjects(environment, agentDir);
  const hash = path => createHash('sha256').update(path, 'utf8').digest('hex');
  const absent = async fn => {
    try { return await fn(); }
    catch (error) { if (error.code === 'ENOENT') return null; throw error; }
  };

  const inputs = ['repo/subdir', 'alias', 'outside', 'missing'];
  await mkdir(join(root, 'repo/subdir'), { recursive: true });
  await mkdir(join(root, 'outside'));
  await symlink(join(root, 'repo/subdir'), join(root, 'alias'));
  execFileSync('git', ['init', '-q', '--template=', join(root, 'repo')]);
  const identity = [];
  for (const input of inputs) {
    const project = await resolveLocalMemoryProject(environment, join(root, input));
    const directory = localMemoryProjectDirectory(agentDir, project);
    identity.push({ root: relative(root, project.canonicalRoot), canonicalHash: project.key === hash(project.canonicalRoot), hashedDirectory: directory === join(agentDir, 'memory/v1/projects', project.key) });
  }

  const date = '2026-01-01T00:00:00Z';
  const cases = [
    { name: 'persisted', root: '/removed-workspace', metadata: { version: 1, canonicalRoot: '/removed-workspace' } },
    { name: 'legacy', root: '/legacy/workspace', runs: [
      { id: 'old', data: { startedAt: '2025-01-01' } }, { id: 'new', data: { startedAt: date } },
      { id: 'wrong-root', data: { startedAt: '2026-02-01T00:00:00Z', projectRoot: '/unrelated' } }, { id: 'broken', data: 'not JSON' },
    ] },
    { name: 'contended', root: '/contended', held: true, runs: [{ id: 'legacy' }] },
    { name: 'invalid-metadata', root: '/invalid-metadata', metadata: 'not JSON', runs: [{ id: 'legacy' }] },
    { name: 'invalid-version', root: '/invalid-version', metadata: { version: 2, canonicalRoot: '/invalid-version' }, runs: [{ id: 'legacy' }] },
    { name: 'wrong-hash', root: '/wrong-hash', metadata: { version: 1, canonicalRoot: '/other-root' }, runs: [{ id: 'legacy' }] },
    { name: 'noncanonical-path', root: '/former/sub/../noncanonical-path', metadata: { version: 1, canonicalRoot: '/former/sub/../noncanonical-path' }, runs: [{ id: 'legacy' }] },
    { name: 'invalid-key', root: '/invalid-key', key: 'invalid-key', runs: [{ id: 'legacy' }] },
    { name: 'oversized-metadata', root: '/large-metadata', largeMetadata: true, runs: [{ id: 'legacy' }] },
    { name: 'invalid-runs', root: '/invalid-runs', runs: [
      { id: 'wrong-key', data: { projectKey: 'f'.repeat(64) } }, { id: 'wrong-id', data: { sessionId: 'other-id' } },
      { id: 'bad-date', data: { startedAt: 'yesterday' } }, { id: 'wrong-kind', data: { kind: 'ordinary' } },
      { id: 'wrong-version', data: { version: 2 } }, { id: 'invalid.run' }, { id: 'oversized-run', large: true },
    ] },
    { name: 'project-link', root: '/project-link', link: 'project', runs: [{ id: 'legacy' }] },
    { name: 'metadata-link', root: '/metadata-link', link: 'metadata', runs: [{ id: 'legacy' }] },
    { name: 'runs-link', root: '/runs-link', link: 'runs', runs: [{ id: 'legacy' }] },
    { name: 'run-link', root: '/run-link', link: 'run', runs: [{ id: 'legacy' }] },
    { name: 'manifest-link', root: '/manifest-link', link: 'manifest', runs: [{ id: 'legacy' }] },
  ];
  const expected = { identity, empty: await discover() };
  const leases = [];
  const directories = new Map();
  try {
    for (const test of cases) {
      const { name, root: canonicalRoot, key = hash(canonicalRoot), link } = test;
      const directory = localMemoryProjectDirectory(agentDir, { canonicalRoot, key });
      const target = join(root, 'links', name);
      let disk = directory;
      if (link === 'project') {
        await mkdir(join(directory, '..'), { recursive: true });
        await mkdir(target, { recursive: true });
        await symlink(target, directory);
        disk = target;
      } else await mkdir(directory, { recursive: true });
      directories.set(name, directory);
      const metadata = join(disk, 'project.json');
      if (test.metadata) await writeFile(metadata, typeof test.metadata === 'string' ? test.metadata : JSON.stringify(test.metadata));
      if (test.largeMetadata) await writeFile(metadata, JSON.stringify({ version: 1, canonicalRoot, padding: 'x'.repeat(64 * 1024) }));
      if (link === 'metadata') {
        await mkdir(join(target, '..'), { recursive: true });
        await writeFile(target, JSON.stringify({ version: 1, canonicalRoot }));
        await symlink(target, metadata);
      }
      let runs = join(disk, 'runs');
      if (link === 'runs') {
        await mkdir(target, { recursive: true });
        await symlink(target, runs);
        runs = target;
      }
      for (const run of test.runs ?? []) {
        let runDirectory = join(runs, run.id);
        if (link === 'run') {
          await mkdir(runs, { recursive: true });
          await mkdir(target, { recursive: true });
          await symlink(target, runDirectory);
          runDirectory = target;
        } else await mkdir(runDirectory, { recursive: true });
        const path = join(runDirectory, 'manifest.json');
        const text = typeof run.data === 'string' ? run.data : JSON.stringify({
          version: 1, kind: 'memory', projectRoot: canonicalRoot, projectKey: key, sessionId: run.id, startedAt: date,
          ...run.data, ...(run.large ? { padding: 'x'.repeat(1024 * 1024) } : {}),
        });
        if (link === 'manifest') {
          await mkdir(join(target, '..'), { recursive: true });
          await writeFile(target, text);
          await symlink(target, path);
        } else await writeFile(path, text);
      }
      if (test.held) {
        const lease = await acquireLocalMemoryLease(environment, directory);
        if (!lease) throw Error(`could not acquire fixture lease: ${name}`);
        leases.push(lease);
      }
    }
    const persistedPath = join(directories.get('persisted'), 'project.json');
    const before = await stat(persistedPath);
    expected.first = await discover();
    const after = await stat(persistedPath);
    expected.persistedUnchanged = before.ino === after.ino && before.mtimeMs === after.mtimeMs;
    expected.persistedText = await readFile(persistedPath, 'utf8');
    expected.contendedMetadata = await absent(() => readFile(join(directories.get('contended'), 'project.json'), 'utf8'));
    const legacy = directories.get('legacy');
    const legacyMetadata = join(legacy, 'project.json');
    expected.legacyText = await readFile(legacyMetadata, 'utf8');
    expected.legacyMode = (await stat(legacyMetadata)).mode & 0o777;
    expected.backfillLeftovers = (await readdir(legacy)).filter(entry => entry.endsWith('.tmp') || entry.startsWith('writer.owner.'));
    await rm(join(legacy, 'runs'), { recursive: true });
  } finally { for (const lease of leases) await lease.release(); }
  expected.second = await discover();
  expected.afterReleaseText = await readFile(join(directories.get('contended'), 'project.json'), 'utf8');
  const text = JSON.stringify({ inputs, date, cases, expected }, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(output, text);
  else if (await readFile(output, 'utf8') !== text) throw Error('Memory project oracle differs');
  console.log(`Memory project oracle: ${inputs.length} identity inputs, ${cases.length} stored projects`);
} finally { await rm(temporary, { recursive: true, force: true }); }
