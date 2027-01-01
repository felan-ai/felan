import { posix } from 'node:path';
import type { AgentRuntime } from '@felan-ai/agent-core';
import { expect, it, vi } from 'vitest';
import { WorkspaceService } from '../src/workspace/index.js';

const cwd = '/sandbox/repo';
const entries = (n: number) => Array.from({ length: n }, (_, index) => `fixture-${String(index).padStart(4, '0')}.txt`);
const dirs = new Map([['.', entries(5)], ['small', entries(50)], ['large', entries(600)]]);

function fixture(status = output('{"kind":"status","prefix":"","truncated":false}\n# branch.head main\0')) {
  const calls: string[] = [];
  const exec: AgentRuntime['exec'] = async (command, args) => {
    if (command === 'node') {
      const op = args[3]!;
      calls.push(op);
      if (op === 'root') return output(JSON.stringify(args[4]));
      if (op === 'fingerprint') return output(JSON.stringify('a'.repeat(64)));
      if (op === 'git-status') return status;
      if (op === 'list') {
        const [path] = JSON.parse(args[5]!) as [string];
        return output(JSON.stringify(dirs.get(path)!.map(name => ({ name, path: posix.join(path, name), type: 'file' }))));
      }
      if (op === 'paths') return output(JSON.stringify((JSON.parse(args[5]!) as string[]).map(path => ({ absolute: posix.join(args[4]!, path),
        ...(dirs.has(path) ? { kind: 'directory' } : { kind: 'file', identity: 'file', size: 2 }) }))));
    }
    throw new Error('Unexpected runtime command');
  };
  const runtime = {
    kind: 'docker', cwd, exec,
    async readFile() { calls.push('readFile'); return Buffer.from('ok'); },
  } as unknown as AgentRuntime;
  const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: runtime.cwd }) });
  return { service, calls };
}

function output(stdout: string) { return { stdout, code: 0, killed: false, stderr: '' }; }

it('uses two runtime calls for a new listing and one for a cached listing at every measured size', async () => {
  for (const [path, names] of dirs) {
    const { service, calls } = fixture();
    try {
      for (const expected of [['root', 'list'], ['list']]) {
        const result = await service.call('session', 'files.list', { path }, 'view');
        expect(result.available && result.entries).toHaveLength(names.length);
        expect(calls.splice(0)).toEqual(expected);
      }
    } finally { await service.close(); }
  }
});

it('bounds runtime file reads and Git status and uses one command per watcher poll', async () => {
  const files = fixture();
  const git = fixture();
  vi.useFakeTimers();
  try {
    for (const initial of [true, false]) {
      expect(await files.service.call('session', 'files.read', { path: 'example.txt' }, 'view')).toMatchObject({ kind: 'text', content: 'ok' });
      expect(files.calls.splice(0)).toEqual([...(initial ? ['root'] : []), 'paths', 'readFile', 'paths']);
      expect(await git.service.call('session', 'git.status', {}, 'view')).toMatchObject({ repository: true, branch: 'main' });
      expect(git.calls.splice(0)).toEqual([...(initial ? ['root'] : []), 'git-status']);
    }
    await files.service.call('session', 'watch.start', {}, 'view');
    expect(files.calls.splice(0)).toEqual(['fingerprint']);
    await vi.advanceTimersByTimeAsync(1_999);
    expect(files.calls).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(files.calls.splice(0)).toEqual(['fingerprint']);
  } finally { await files.service.close(); await git.service.close(); vi.useRealTimers(); }
});

it('drops an incomplete status record and does not report a total when Git output was truncated', async () => {
  const { service, calls } = fixture(output('{"kind":"status","prefix":"","truncated":true}\n# branch.head main\0? complete.txt\0? partial'));
  try {
    expect(await service.call('session', 'git.status', {}, 'view')).toEqual({ available: true, repository: true, prefix: '',
      branch: 'main', changes: [{ path: 'complete.txt', status: 'untracked', staged: false }], truncated: true });
    expect(calls).toEqual(['root', 'git-status']);
  } finally { await service.close(); }
});

it('expires a cached folder after five seconds and invalidates it on rebind even at the same cwd', async () => {
  const { service, calls } = fixture();
  vi.useFakeTimers({ toFake: ['performance'] });
  const list = () => service.call('session', 'files.list', { path: '.' }, 'view');
  try {
    await list();
    expect(calls.splice(0)).toEqual(['root', 'list']);
    vi.advanceTimersByTime(4_999);
    await list();
    expect(calls.splice(0)).toEqual(['list']);
    vi.advanceTimersByTime(1);
    await list();
    expect(calls.splice(0)).toEqual(['root', 'list']);
    service.rebind('session');
    await list();
    expect(calls.splice(0)).toEqual(['root', 'list']);
  } finally { await service.close(); vi.useRealTimers(); }
});
