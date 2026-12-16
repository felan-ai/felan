import { createHash } from 'node:crypto';
import assert from 'node:assert/strict';
import { copyFileSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export function memoryDirectory(agent, cwd) {
  const key = createHash('sha256').update(cwd).digest('hex');
  return join(agent, 'memory/v1/projects', key);
}

export function seedMemory(agent, cwd) {
  const project = memoryDirectory(agent, cwd), current = join(project, 'current');
  mkdirSync(current, { mode: 0o700, recursive: true });
  const metadata = { version: 1, canonicalRoot: cwd };
  writeFileSync(join(project, 'project.json'), JSON.stringify(metadata, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
  for (const name of ['index.md', 'summary.md']) {
    copyFileSync(new URL(`../../session-cases/fixtures/memory/${name}`, import.meta.url), join(current, name));
  }
}

export async function makeMemoryDue(agent, cwd, name) {
  const { createSessionCheckpoint } = await import('../../../original/packages/ext-memory/dist/checkpoint.js');
  const directory = memoryDirectory(agent, cwd), path = join(directory, 'state.json');
  const state = JSON.parse(readFileSync(path, 'utf8'));
  const sessionFile = join(agent, 'sessions', `--${cwd.slice(1).replaceAll('/', '-')}--`, `${name}.jsonl`);
  const [header, ...entries] = readFileSync(sessionFile, 'utf8').trimEnd().split('\n').map(JSON.parse);
  const fixture = readFileSync(new URL(`../../session-cases/fixtures/${name}.jsonl`, import.meta.url), 'utf8');
  const branch = fixture.trimEnd().split('\n').slice(1).map(JSON.parse);
  assert.deepEqual(entries.slice(0, branch.length), branch);
  const checkpoint = createSessionCheckpoint({ getSessionFile: () => sessionFile, getSessionId: () => header.id,
    getLeafId: () => branch.at(-1).id, getBranch: () => branch });
  const recordedAt = '2022-01-03T03:04:09.000Z';
  state.pending[header.id] = { checkpoint, recordedAt, acceptedUpdates: 5 };
  state.updatedAt = recordedAt;
  writeFileSync(path, JSON.stringify(state, null, 2) + '\n');
}

export function retainedMemoryManifest(project) {
  const runs = readdirSync(join(project, 'runs'), { withFileTypes: true });
  if (runs.length === 0) return;
  assert.equal(runs.length, 1, 'Expected one retained memory run');
  const [run] = runs;
  assert(run.isDirectory());
  assert(/^[a-f0-9-]+$/.test(run.name));
  try { return readFileSync(join(project, 'runs', run.name, 'manifest.json'), 'utf8'); }
  catch (error) { if (error.code !== 'ENOENT') throw error; }
}

export function memoryWriterOwner(project) {
  const owners = readdirSync(project, { withFileTypes: true }).filter(entry =>
    /^writer\.owner\.[0-9a-f-]{36}\.json$/.test(entry.name));
  assert.equal(owners.length, 1, 'Expected one memory writer owner');
  const [owner] = owners;
  assert(owner.isFile());
  return readFileSync(join(project, owner.name), 'utf8');
}
