import { access, mkdir, mkdtemp, readFile, readdir, rm, stat, utimes, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const leaseModule = new URL('../../../original/packages/ext-memory/dist/local/lease.js', import.meta.url);
const coreModule = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const output = new URL('lease.json', import.meta.url);
try { await Promise.all([access(leaseModule), access(coreModule)]); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory or agent-core dist is absent');
  process.exit(77);
}
const root = await mkdtemp('/tmp/felan-memory-lease-');
try {
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = join(root, name);
    await mkdir(process.env[key]);
  }
  const { HostAgentRuntime } = await import(coreModule);
  const { acquireLocalMemoryLease } = await import(leaseModule);
  const runtime = new HostAgentRuntime(root, { pathAccess: 'host', sessionStorageRoot: join(root, 'session'), agentStorageRoot: process.env.FELAN_AGENT_DIR });
  const leases = [];
  const acquire = async name => {
    const lease = await acquireLocalMemoryLease({ runtime }, join(root, name), { staleMs: 30_000, updateMs: 1_000 });
    if (lease) leases.push(lease);
    return lease;
  };
  const owner = (name, lease) => join(root, name, `writer.owner.${lease.token}.json`);
  const lock = name => join(root, name, 'writer.lock');
  const gate = name => join(root, name, 'writer.gate.lock');
  const exists = async path => {
    try { await access(path); return true; }
    catch (error) { if (error.code === 'ENOENT') return false; throw error; }
  };
  const touch = (path, milliseconds) => utimes(path, milliseconds / 1000, milliseconds / 1000);
  const eventually = async predicate => {
    const deadline = performance.now() + 20_000;
    while (performance.now() < deadline) {
      if (await predicate()) return true;
      await sleep(50);
    }
    return false;
  };
  const prepareLegacy = async (name, modifiedAt, marker = false) => {
    await mkdir(lock(name), { recursive: true });
    const ownerPath = join(lock(name), 'owner.json');
    await writeFile(ownerPath, '{"token":"legacy"}');
    if (marker) await writeFile(join(lock(name), 'marker'), 'owned elsewhere');
    await touch(lock(name), modifiedAt);
    return ownerPath;
  };
  const expected = {};
  try {
    const first = await acquire('single');
    const firstOwner = owner('single', first);
    const contended = !await acquire('single');
    const initial = await first.verify();
    await writeFile(firstOwner, '{"token":"new-owner"}\n');
    const fenced = !await first.verify();
    const signaled = first.compromised.aborted;
    await first.release();
    await first.release();
    expected.singleOwner = { contended, initial, fenced, signaled, replacement: await readFile(firstOwner, 'utf8') };

    const stale = await acquire('expired');
    const staleOwner = owner('expired', stale);
    await touch(lock('expired'), Date.now() - 86_400_000);
    await touch(gate('expired'), Date.now() - 86_400_000);
    const next = await acquire('expired');
    expected.staleTakeover = { oldFenced: !await stale.verify(), newCurrent: await next.verify(), oldMetadata: await exists(staleOwner) };
    await next.release();
    await stale.release();

    const active = await acquire('heartbeat');
    const before = (await stat(lock('heartbeat'))).mtimeMs;
    const updated = await eventually(async () => (await stat(lock('heartbeat'))).mtimeMs !== before);
    const verified = await active.verify();
    const healthy = !active.compromised.aborted;
    await rm(lock('heartbeat'), { recursive: true });
    const compromise = await eventually(() => active.compromised.aborted);
    expected.heartbeat = { updated, verified, healthy, compromise, fenced: !await active.verify() };
    await active.release();

    const legacyOwner = await prepareLegacy('legacy', Date.now() - 86_400_000);
    const migrated = await acquire('legacy');
    const freshOwner = await prepareLegacy('fresh', Date.now() + 30_000);
    expected.legacyMigration = {
      staleOwner: await exists(legacyOwner), current: await migrated.verify(),
      freshBlocked: !await acquire('fresh'), freshOwner: await readFile(freshOwner, 'utf8'),
    };
    await migrated.release();

    const populatedOwner = await prepareLegacy('populated', Date.now() - 86_400_000, true);
    expected.populatedLegacy = { blocked: !await acquire('populated'), owner: await exists(populatedOwner), marker: await readFile(join(lock('populated'), 'marker'), 'utf8') };

    const old = await acquire('successor');
    const oldOwner = owner('successor', old);
    await rm(lock('successor'), { recursive: true });
    await rm(gate('successor'), { recursive: true });
    const successor = await acquire('successor');
    await old.release();
    expected.successor = { current: await successor.verify(), oldMetadata: await exists(oldOwner), blocked: !await acquire('successor') };
    await successor.release();

    const blocker = join(root, 'fault', 'writer.owner.unexpected');
    await mkdir(blocker, { recursive: true });
    let failed = false;
    try { await acquire('fault'); }
    catch { failed = true; }
    const after = (await readdir(join(root, 'fault'))).filter(name => name.startsWith('writer.owner.')).sort();
    await rm(blocker, { recursive: true });
    const recovered = await acquire('fault');
    expected.acquisitionCleanup = { failed, after, recovered: await recovered.verify() };
  } finally { for (const lease of leases) await lease.release(); }
  if (!expected.heartbeat.updated || !expected.heartbeat.compromise) throw Error(`Lease heartbeat did not run: ${JSON.stringify(expected.heartbeat)}`);
  const text = JSON.stringify(expected, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(output, text);
  else if (await readFile(output, 'utf8') !== text) throw Error('Memory lease oracle differs');
  console.log(`Memory lease oracle: ${Object.keys(expected).length} cases`);
} finally { await rm(root, { recursive: true, force: true }); }
