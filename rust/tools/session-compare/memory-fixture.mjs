import { createHash } from 'node:crypto';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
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
  const { createSessionCheckpoint } = await import('../../../packages/ext-memory/dist/checkpoint.js');
  const directory = memoryDirectory(agent, cwd), path = join(directory, 'state.json');
  const state = JSON.parse(readFileSync(path, 'utf8'));
  const sessionFile = join(agent, 'sessions', `--${cwd.slice(1).replaceAll('/', '-')}--`, `${name}.jsonl`);
  const [header, ...entries] = readFileSync(sessionFile, 'utf8').trimEnd().split('\n').map(JSON.parse);
  const checkpoint = createSessionCheckpoint({ getSessionFile: () => sessionFile, getSessionId: () => header.id,
    getLeafId: () => entries.at(-1).id, getBranch: () => entries });
  const recordedAt = '2022-01-03T03:04:09.000Z';
  state.pending[header.id] = { checkpoint, recordedAt, acceptedUpdates: 5 };
  state.updatedAt = recordedAt;
  writeFileSync(path, JSON.stringify(state, null, 2) + '\n');
}
