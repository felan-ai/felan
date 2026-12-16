import { access, mkdir, readFile, readdir, stat } from 'node:fs/promises';
import { join } from 'node:path';

const pkg = new URL('../../../original/packages/ext-memory/dist/', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/', import.meta.url);
try { await access(new URL('index.js', pkg)); }
catch (error) {
  if (error.code !== 'ENOENT') throw error;
  console.log('SKIP: ext-memory dist is absent');
  process.exit(77);
}
const [root, action] = process.argv.slice(2);
if (!/^\/tmp\/felan-memory-peer-[0-9A-Za-z]+$/.test(root)) throw new Error('Expected an isolated fixture directory under /tmp');
for (const [k, d] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
  process.env[k] = join(root, d);
  await mkdir(process.env[k], { recursive: true });
}
const { HostAgentRuntime } = await import(new URL('index.js', core));
const { LocalMemoryStore, resolveLocalMemoryProject } = await import(new URL('index.js', pkg));
const { acquireLocalFileLock } = await import(new URL('local/lock.js', pkg));
const { acquireLocalMemoryLease } = await import(new URL('local/lease.js', pkg));
const agentDir = join(root, action === 'baseline' ? 'agent-baseline' : 'agent');
const runtime = new HostAgentRuntime(root, { pathAccess: 'host', sessionStorageRoot: join(root, 'session'), agentStorageRoot: agentDir });
const environment = { runtime };
const project = await resolveLocalMemoryProject(environment, root);
const store = new LocalMemoryStore(environment, agentDir, project);
const [first, second, third] = [1, 2, 3].map(n => ({
  sessionId: 'session', sessionFile: 'legacy-session.jsonl', leafId: `leaf-${n}`, transcriptDigest: `${n}`.repeat(64),
}));
async function record(checkpoint, now) {
  const original = Date.prototype.toISOString;
  try { Date.prototype.toISOString = () => now; return await store.recordCheckpoint(checkpoint); }
  finally { Date.prototype.toISOString = original; }
}
const result = {};
if (action === 'contended') {
  let lock;
  try { lock = await acquireLocalFileLock(environment, store.statePath, { realpath: false }); }
  catch (error) { result.code = error.code; result.message = error.message; }
  finally { await lock?.release(); }
  const lease = await acquireLocalMemoryLease(environment, store.projectDirectory);
  result.writerAvailable = Boolean(lease);
  await lease?.release();
} else if (action === 'write') {
  result.wrote = await record(second, '2026-03-04T05:06:08.001Z');
  result.state = await readFile(store.statePath, 'utf8');
} else if (action === 'baseline') {
  await store.initialize(Date.parse('2026-03-04T05:06:06.001Z'));
  result.wrote = [];
  for (const [checkpoint, now] of [[first, '2026-03-04T05:06:07.001Z'], [second, '2026-03-04T05:06:08.001Z'], [third, '2026-03-04T05:06:09.001Z']]) {
    result.wrote.push(await record(checkpoint, now));
  }
  for (const [name, path] of Object.entries({
    state: store.statePath, control: store.controlPath, project: join(store.projectDirectory, 'project.json'),
    index: join(store.currentDirectory, 'index.md'), summary: join(store.currentDirectory, 'summary.md'),
  })) result[name] = await readFile(path, 'utf8');
  result.files = await readdir(store.projectDirectory);
  result.directories = [];
  for (const name of result.files) if ((await stat(join(store.projectDirectory, name))).isDirectory()) result.directories.push(name);
  const lease = await acquireLocalMemoryLease(environment, store.projectDirectory);
  try {
    result.owner = await readFile(join(store.projectDirectory, `writer.owner.${lease.token}.json`), 'utf8');
    result.pid = process.pid;
  } finally { await lease.release(); }
} else if (action === 'hold') {
  const lock = await acquireLocalFileLock(environment, store.statePath, { realpath: false });
  try { console.log('ready'); for await (const _ of process.stdin) break; }
  finally { await lock.release(); }
} else throw new Error(`Unknown action: ${action}`);
console.log(JSON.stringify(result));
