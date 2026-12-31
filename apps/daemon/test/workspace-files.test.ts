import { mkdir, mkdtemp, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, posix } from 'node:path';
import { HostAgentRuntime, type AgentRuntime } from '@felan-ai/agent-core';
import { WORKSPACE_LIMITS, type WorkspaceEvent } from '@felan-ai/session-protocol';
import { afterEach, expect, it, vi } from 'vitest';
import { SessionServer } from '../src/daemon/server.js';
import { WorkspaceService } from '../src/workspace/index.js';
import { TestHostConfiguration } from './fixtures/host-services.js';
import { fixture, fixtures, realFixture } from './fixtures/registry.js';

const cleanups: (() => void | Promise<void>)[] = [];
afterEach(async () => {
  vi.useRealTimers();
  for (const dispose of cleanups.splice(0).reverse()) await dispose();
  for (const dispose of fixtures.splice(0)) await dispose();
});

async function hostFixture() {
  const tmp = await realpath(await mkdtemp(join(tmpdir(), 'workspace-files-')));
  cleanups.push(() => rm(tmp, { recursive: true, force: true }));
  const root = join(tmp, 'workspace');
  await mkdir(root);
  const runtime = new HostAgentRuntime(root, { sessionStorageRoot: tmp, agentStorageRoot: tmp, pathAccess: 'host' });
  const service = new WorkspaceService({ lookup: async () => ({ runtime, folder: root }) });
  cleanups.push(() => service.close());
  return { tmp, root, runtime, service };
}

it('bounds file reads, classifies bytes and resolves only paths inside the session folder', async () => {
  const { tmp, root, service } = await hostFixture();
  await mkdir(join(root, 'sub'));
  await mkdir(join(tmp, 'outside'));
  await Promise.all([
    writeFile(join(root, 'sub', 'notes.md'), 'inside\n'),
    writeFile(join(root, 'binary'), Buffer.from([0x41, 0, 0x42])),
    writeFile(join(root, 'bad-utf8'), Buffer.from([0xff])),
    writeFile(join(root, 'maximum'), Buffer.alloc(WORKSPACE_LIMITS.fileBytes, 'a')),
    writeFile(join(root, 'large'), Buffer.alloc(WORKSPACE_LIMITS.fileBytes + 1, 'a')),
    writeFile(join(tmp, 'outside', 'notes.md'), 'outside\n'),
    symlink(join(root, 'sub'), join(root, 'alias'), 'junction'),
    symlink(join(tmp, 'outside'), join(root, 'escape'), 'junction'),
  ]);
  const read = (path: string) => service.call('session', 'files.read', { path }, 'view');
  expect(await read('alias/notes.md')).toEqual({ kind: 'text', content: 'inside\n', language: 'markdown' });
  expect(await read('binary')).toEqual({ kind: 'binary' });
  expect(await read('bad-utf8')).toEqual({ kind: 'binary' });
  const maximum = await read('maximum');
  expect(maximum.kind === 'text' && maximum.content.length).toBe(WORKSPACE_LIMITS.fileBytes);
  expect(await read('large')).toEqual({ kind: 'too-large', size: WORKSPACE_LIMITS.fileBytes + 1 });
  expect(await read('missing')).toEqual({ kind: 'missing' });
  expect(await read('sub')).toEqual({ kind: 'missing' });
  await expect(read('escape/notes.md')).rejects.toMatchObject({ code: 'invalid_request' });
  await expect(read('escape/nonexistent/file')).rejects.toMatchObject({ code: 'invalid_request' });
  await expect(read('../outside/notes.md')).rejects.toMatchObject({ code: 'invalid_request' });
  await expect(service.call('session', 'files.list', { path: 'escape' }, 'view')).rejects.toMatchObject({ code: 'invalid_request' });
  expect(await service.call('session', 'files.resolve', { paths: ['./alias/notes.md', 'escape/notes.md', 'sub', 'missing'] }, 'view')).toEqual([
    { input: './alias/notes.md', path: 'alias/notes.md', kind: 'file' }, { input: 'sub', path: 'sub', kind: 'directory' },
  ]);
  expect(await service.call('session', 'files.list', { path: '.' }, 'view')).toMatchObject({ available: true, entries: [
    { name: 'alias', type: 'directory' }, { name: 'sub', type: 'directory' }, { name: 'bad-utf8' }, { name: 'binary' }, { name: 'large' }, { name: 'maximum' },
  ] });
  await rm(root, { recursive: true, force: true });
  expect(await service.call('session', 'files.list', { path: '.' }, 'view')).toEqual({ available: false, reason: 'folder-missing' });
  expect(await service.call('session', 'git.status', {}, 'view')).toEqual({ available: false, reason: 'folder-missing' });
});

it('refuses Git metadata through direct paths and links in every Files view', async () => {
  const { root, service } = await hostFixture();
  await mkdir(join(root, 'nested', '.git'), { recursive: true });
  const privateDir = join(root, 'nested', '.git');
  await writeFile(join(privateDir, 'config'), 'private fixture');
  await symlink(privateDir, join(root, 'alias'), 'junction');
  for (const path of ['nested/.git/config', 'alias/config']) {
    await expect(service.call('session', 'files.read', { path }, 'view')).rejects.toMatchObject({ code: 'invalid_request' });
  }
  for (const path of ['nested/.git', 'alias']) {
    await expect(service.call('session', 'files.list', { path }, 'view')).rejects.toMatchObject({ code: 'invalid_request' });
  }
  expect(await service.call('session', 'files.list', { path: '.' }, 'view')).toMatchObject({ entries: [{ path: 'nested' }] });
  expect(await service.call('session', 'files.find', { query: 'config' }, 'view')).toEqual([]);
  expect(await service.call('session', 'files.resolve', { paths: ['nested/.git/config', 'alias/config', 'nested'] }, 'view'))
    .toEqual([{ input: 'nested', path: 'nested', kind: 'directory' }]);
});

function virtualFixture() {
  const root = '/virtual/session-folder';
  const fileNames = Array.from({ length: WORKSPACE_LIMITS.directoryEntries + 1 }, (_, index) => `entry-${index.toString().padStart(4, '0')}`);
  let fingerprint = 'a'.repeat(64);
  const exec = vi.fn<AgentRuntime['exec']>(async (command, args) => {
    if (command === 'env' && args.includes('git')) return { stdout: '', stderr: 'fatal: not a git repository', code: 128, killed: false };
    if (command !== 'node') throw new Error('Unexpected virtual command');
    const operation = args[3];
    expect(args[4]).toBe(root);
    const value = operation === 'root' ? root : operation === 'fingerprint' ? fingerprint :
      (JSON.parse(args[5]!) as string[]).map(name => ({ absolute: posix.join(root, name), ...(name === '.' ? { kind: 'directory' } :
        { kind: 'file', identity: 'virtual', size: 8 }) }));
    return { stdout: JSON.stringify(value), stderr: '', code: 0, killed: false };
  });
  const readFile = vi.fn<AgentRuntime['readFile']>(async () => Buffer.from('virtual\n'));
  const listFiles = vi.fn<AgentRuntime['listFiles']>(async () => fileNames);
  const writeFile = vi.fn<AgentRuntime['writeFile']>();
  const runtime = { kind: 'docker', cwd: root, exec, readFile, listFiles, writeFile } as unknown as AgentRuntime;
  const lookup = vi.fn(async () => ({ runtime, folder: root }));
  const service = new WorkspaceService({ lookup });
  cleanups.push(() => service.close());
  return { root, runtime, service, lookup, exec, readFile, listFiles, setFingerprint: (next: string) => { fingerprint = next.repeat(64); } };
}

it('lists at most 5,000 files, finds paths, and reads through the four-method runtime', async () => {
  const { service, root, listFiles, readFile } = virtualFixture();
  const listed = await service.call('session', 'files.list', { path: '.' }, 'view');
  expect(listed.available && listed.entries).toHaveLength(WORKSPACE_LIMITS.directoryEntries);
  expect(listFiles).toHaveBeenCalledWith(root, expect.objectContaining({ limit: WORKSPACE_LIMITS.directoryEntries }));
  expect(await service.call('session', 'files.find', { query: 'ENTRY-4321' }, 'view')).toEqual([{ name: 'entry-4321', path: 'entry-4321', type: 'file' }]);
  expect(await service.call('session', 'files.read', { path: 'entry-4321' }, 'view')).toEqual({ kind: 'text', content: 'virtual\n', language: 'plaintext' });
  expect(readFile).toHaveBeenCalledWith(`${root}/entry-4321`, { maxBytes: WORKSPACE_LIMITS.fileBytes });
});

it('refuses control methods before session lookup', async () => {
  const { service, lookup } = virtualFixture();
  await expect(service.call('session', 'git.action', { type: 'commit', message: 'not allowed' }, 'view')).rejects.toMatchObject({ code: 'forbidden' });
  await expect(service.call('session', 'git.commitMessage', {}, 'view')).rejects.toMatchObject({ code: 'forbidden' });
  await expect(service.call('session', 'browser.send', { id: 'tab', data: '{"type":"input_keyboard"}' }, 'view')).rejects.toMatchObject({ code: 'forbidden' });
  expect(lookup).not.toHaveBeenCalled();
});

it.each(['runtime', 'registry wrapper'] as const)('runs view reads and watch startup inside runtime.passive through the %s, but not control calls', async mode => {
  const { root, runtime, service, lookup, exec, readFile } = virtualFixture();
  const entered = vi.fn();
  let passive = false;
  runtime.passive = async function (this: AgentRuntime, operation) {
    expect(this).toBe(runtime);
    entered();
    const previous = passive;
    passive = true;
    try { return await operation(); } finally { passive = previous; }
  };
  const originalExec = exec.getMockImplementation()!;
  exec.mockImplementation((command, args, options) => {
    expect(passive).toBe(!control);
    return originalExec(command, args, options);
  });
  readFile.mockImplementation(async () => {
    expect(passive).toBe(true);
    return Buffer.from('virtual\n');
  });
  runtime.watch = vi.fn(async () => {
    expect(passive).toBe(true);
    return vi.fn();
  });
  if (mode === 'registry wrapper') {
    const { registry } = await fixture();
    lookup.mockResolvedValue({ folder: root, runtime: registry.processes.wrap(runtime, { root: 'session', session: 'session' }) });
  }
  let control = false;
  const viewer = service.subscribe('session', vi.fn());
  await expect(viewer.call('files.read', { path: 'entry-4321' }, 'view')).resolves.toMatchObject({ content: 'virtual\n' });
  await expect(viewer.call('git.status', {}, 'control')).resolves.toMatchObject({ repository: false });
  await expect(viewer.call('watch.start', {}, 'view')).resolves.toBeNull();
  expect(runtime.watch).toHaveBeenCalledOnce();
  await viewer.call('watch.stop', {}, 'view');
  expect(entered).toHaveBeenCalledTimes(3);
  control = true;
  await expect(viewer.call('git.action', { type: 'stage', paths: ['entry-4321'] }, 'control'))
    .rejects.toThrow('A Git repository is required.');
  expect(entered).toHaveBeenCalledTimes(3);
});

it('polls for changes only while subscriptions own a watch', async () => {
  vi.useFakeTimers();
  const { service, setFingerprint, exec } = virtualFixture();
  const listener = vi.fn<(event: WorkspaceEvent) => void>();
  const first = service.subscribe('session', listener);
  const second = service.subscribe('session', vi.fn());
  const unrelated = vi.fn();
  service.subscribe('other', unrelated);
  expect(await first.call('watch.start', {}, 'view')).toBeNull();
  await first.call('watch.start', {}, 'view');
  await second.call('watch.start', {}, 'view');
  await vi.advanceTimersByTimeAsync(2_000);
  expect(listener).not.toHaveBeenCalled();
  setFingerprint('b');
  await vi.advanceTimersByTimeAsync(2_000);
  expect(listener).toHaveBeenCalledExactlyOnceWith({ type: 'event', event: 'watch.changed', data: {} });
  expect(unrelated).not.toHaveBeenCalled();
  await second.call('watch.stop', {}, 'view');
  await second.call('watch.stop', {}, 'view');
  expect(exec).toHaveBeenCalledTimes(3);
  await vi.advanceTimersByTimeAsync(2_000);
  expect(exec).toHaveBeenCalledTimes(4);
  first.close();
  await vi.advanceTimersByTimeAsync(6_000);
  expect(exec).toHaveBeenCalledTimes(4);
  await expect(first.call('watch.start', {}, 'view')).rejects.toMatchObject({ code: 'unavailable' });
});

it.each(['watch stop', 'view close', 'session close', 'service close'] as const)('releases the native watcher on %s', async close => {
  const { runtime, service, exec, root } = virtualFixture();
  let change: (() => void) | undefined;
  const stop = vi.fn();
  runtime.watch = vi.fn(async (_directory: string, callback: () => void) => { change = callback; return stop; });
  const listener = vi.fn();
  const subscription = service.subscribe('session', listener);
  await subscription.call('watch.start', {}, 'view');
  expect(runtime.watch).toHaveBeenCalledExactlyOnceWith(root, expect.any(Function));
  expect(exec).toHaveBeenCalledTimes(1);
  change?.();
  service.refresh('session');
  expect(listener).toHaveBeenCalledTimes(2);
  if (close === 'watch stop') await subscription.call('watch.stop', {}, 'view');
  else if (close === 'view close') subscription.close();
  else if (close === 'session close') await service.sessionClosed('session');
  else service.close();
  change?.();
  expect(listener).toHaveBeenCalledTimes(2);
  expect(stop).toHaveBeenCalledTimes(1);
});

it('restores an open evicted session without running the agent, refreshes after a tool, and does not reopen a closed session', async () => {
  const turn = vi.fn();
  const f = await realFixture(turn);
  const id = f.root.sessionId;
  await writeFile(join(f.cwd, 'evicted.md'), 'still here\n');
  expect(await f.registry.evictIdle()).toContain(id);
  expect(f.registry.binding(id)).toBeUndefined();
  const server = new SessionServer({ registry: f.registry, models: f.root.runtime.session.modelRuntime, version: 'fixture',
    configuration: new TestHostConfiguration({ definitions: [], assertCurrent: () => f.registry.assertAdmission() }) });
  cleanups.push(() => server.close());
  const listener = vi.fn();
  const subscription = server.workspace.subscribe(id, listener);
  expect(await subscription.call('files.read', { path: 'evicted.md' }, 'view')).toEqual({ kind: 'text', content: 'still here\n', language: 'markdown' });
  expect(f.store.sessionMetadata(id)).toMatchObject({ state: 'open', residency: 'warm', run: { state: 'idle' } });
  expect(turn).not.toHaveBeenCalled();
  await subscription.call('watch.start', {}, 'view');
  f.registry.projection(id).publish({ type: 'tool.updated', tool: { id: 'tool', message: 'message', name: 'edit', state: 'completed', output: '', truncated: false } });
  expect(listener).toHaveBeenCalledWith({ type: 'event', event: 'watch.changed', data: {} });
  await f.registry.close(id);
  await expect(subscription.call('files.read', { path: 'evicted.md' }, 'view')).rejects.toMatchObject({ code: 'unavailable', message: 'The session is closed.' });
  expect(f.registry.binding(id)).toBeUndefined();
  expect(f.store.sessionMetadata(id).state).toBe('closed');
});
