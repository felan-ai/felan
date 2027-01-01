import { lstat, mkdir, mkdtemp, readdir, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { createExtensionServiceAccess, createFelanServiceRegistry, type AgentRuntime, type ModelRuntime } from '@felan-ai/agent-core';
import { resolveDaemonTarget } from '@felan-ai/daemon/client';
import { reportWorkspaceBrowserPort, type ProviderSessionContext } from '@felan-ai/daemon/provider';
import { BROWSER_LIVE_VIEW_SERVICE, type BrowserLiveViewService } from '@felan-ai/ext-browser/service';
import { afterEach, describe, expect, it, vi } from 'vitest';
import provider from '../../src/providers/browser-live-view.js';

vi.mock('@felan-ai/daemon/provider', { spy: true });

const sessionId = 'cfe11628-a6e2-7f57-bca6-01d2e0a333af';
const otherSessionId = '117adb7d-2f46-7702-aac3-ea13ed24ab14';
const fixtures: string[] = [];

afterEach(async () => {
  await Promise.all(fixtures.splice(0).map(path => rm(path, { recursive: true, force: true })));
});

async function directory() {
  const path = await mkdtemp(join(tmpdir(), 'felan-live-view-'));
  fixtures.push(path);
  return path;
}

function context(agentDir: string, id = sessionId, kind: AgentRuntime['kind'] = 'host'): ProviderSessionContext {
  return {
    runtime: { kind } as AgentRuntime,
    execution: { context: { resources: { agentDir } } } as unknown as NonNullable<ProviderSessionContext['execution']>,
    sessionId: id, rootSessionId: sessionId, allowedModels: undefined,
    options: undefined, signal: new AbortController().signal,
    modelRuntime: {} as ModelRuntime,
    secretStorage: { read: async () => undefined, write: async () => {}, remove: async () => {} },
    services: createExtensionServiceAccess(createFelanServiceRegistry(), {}),
  };
}

async function create(agentDir: string, id = sessionId) {
  const instance = await provider.create(context(agentDir, id));
  expect(instance.implementations).toHaveLength(1);
  const [implementation] = instance.implementations;
  expect(implementation!.contract).toBe(BROWSER_LIVE_VIEW_SERVICE);
  const service = implementation!.value as BrowserLiveViewService;
  const path = join(agentDir, 'browser-live-view');
  return { instance, service, path, record: join(path, `${id}.json`) };
}

async function activate(agentDir: string, id = sessionId) {
  const view = await create(agentDir, id);
  await view.instance.activate!();
  return view;
}

it('does not publish the port of a browser in a remote runtime without loopback support', async () => {
  const agentDir = await directory();
  const instance = await provider.create(context(agentDir, sessionId, 'daytona'));
  expect(instance.implementations).toEqual([]);
  expect(await readdir(agentDir)).toEqual([]);
  await instance.dispose();
});

it('reports and withdraws in process without writing a file on a remote runtime', async () => {
  const agentDir = await directory();
  const scoped = context(agentDir, sessionId, 'daytona');
  const runtime = { ...scoped.runtime, connectLoopbackWebSocket: vi.fn() };
  const instance = await provider.create({ ...scoped, runtime });
  const service = instance.implementations[0]!.value as BrowserLiveViewService;
  const report = vi.mocked(reportWorkspaceBrowserPort);
  report.mockClear();
  await instance.activate!();
  await service.report({ sessionId, port: 9222 });
  await service.withdraw({ sessionId });
  await service.report({ sessionId, port: 9223 });
  await instance.dispose();
  expect(report.mock.calls).toEqual([[runtime, sessionId, 9222], [runtime, sessionId], [runtime, sessionId, 9223], [runtime, sessionId]]);
  expect(await readdir(agentDir)).toEqual([]);
});

it.skipIf(process.platform !== 'win32')('does not publish without private permissions on Windows', async () => {
  const agentDir = await directory();
  const instance = await provider.create(context(agentDir));
  expect(instance.implementations).toEqual([]);
  expect(await readdir(agentDir)).toEqual([]);
  await instance.dispose();
});

describe.skipIf(process.platform === 'win32')('local browser live view', () => {
  it('keeps the released desktop record while reporting the port in process', async () => {
    const agentDir = await directory();
    const scoped = context(agentDir);
    const runtime = { ...scoped.runtime, connectLoopbackWebSocket: vi.fn() };
    const instance = await provider.create({ ...scoped, runtime });
    const service = instance.implementations[0]!.value as BrowserLiveViewService;
    const record = join(agentDir, 'browser-live-view', `${sessionId}.json`);
    await instance.activate!();
    await service.report({ sessionId, port: 9222 });
    expect(reportWorkspaceBrowserPort).toHaveBeenLastCalledWith(runtime, sessionId, 9222);
    expect(JSON.parse(await readFile(record, 'utf8'))).toEqual({ version: 1, sessionId, port: 9222 });
    await instance.dispose();
    expect(reportWorkspaceBrowserPort).toHaveBeenLastCalledWith(runtime, sessionId);
    await expect(readFile(record)).rejects.toMatchObject({ code: 'ENOENT' });
  });

  it('creates its private directory before the session activates or reports', async () => {
    const { instance, service, path } = await create(await directory());
    expect((await lstat(path)).mode & 0o777).toBe(0o700);
    expect(await readdir(path)).toEqual([]);
    expect(() => service.report({ sessionId, port: 9222 })).toThrow('Browser live view is unavailable.');
    await instance.dispose();
    expect(await readdir(path)).toEqual([]);
  });

  it('reports and replaces the same private record without leaving a temporary file', async () => {
    const { instance, service, path, record } = await activate(await directory());
    for (const port of [1, 65_535]) {
      await service.report({ sessionId, port });
      expect(JSON.parse(await readFile(record, 'utf8'))).toEqual({ version: 1, sessionId, port });
      expect((await lstat(record)).mode & 0o777).toBe(0o600);
      expect(await readdir(path)).toEqual([`${sessionId}.json`]);
    }
    await instance.dispose();
  });

  it('queues reports and withdrawals so the last update wins', async () => {
    const { instance, service, path, record } = await activate(await directory());
    const first = service.report({ sessionId, port: 9222 });
    const clear = service.withdraw({ sessionId });
    const last = service.report({ sessionId, port: 9223 });
    await Promise.all([first, clear, last]);
    expect(JSON.parse(await readFile(record, 'utf8'))).toEqual({ version: 1, sessionId, port: 9223 });
    await Promise.all([service.report({ sessionId, port: 9224 }), service.withdraw({ sessionId }), service.withdraw({ sessionId })]);
    expect(await readdir(path)).toEqual([]);
    await instance.dispose();
  });

  it('disposes behind an in-flight report and rejects further calls', async () => {
    const { instance, service, path } = await activate(await directory());
    const report = service.report({ sessionId, port: 9222 });
    const disposed = instance.dispose();
    expect(() => service.report({ sessionId, port: 9223 })).toThrow('Browser live view is unavailable.');
    expect(() => service.withdraw({ sessionId })).toThrow('Browser live view is unavailable.');
    await Promise.all([report, disposed]);
    await instance.dispose();
    expect(await readdir(path)).toEqual([]);
  });

  it('rejects invalid ports and wrong session IDs before creating files', async () => {
    const { instance, service, path } = await activate(await directory());
    for (const port of [0, -1, 65_536, 1.5, NaN, Infinity, '9222' as unknown as number]) {
      expect(() => service.report({ sessionId, port })).toThrow('Invalid browser live view port.');
    }
    for (const id of [otherSessionId, '', '../escaped', `${sessionId}\n`]) {
      expect(() => service.report({ sessionId: id, port: 9222 })).toThrow('Invalid browser live view session.');
      expect(() => service.withdraw({ sessionId: id })).toThrow('Invalid browser live view session.');
    }
    expect(await readdir(path)).toEqual([]);
    await instance.dispose();
  });

  it('cannot report or remove a file for an invalid bound session ID', async () => {
    const agentDir = await directory();
    const id = '../outside';
    const { instance, service, path } = await activate(agentDir, id);
    const outside = join(agentDir, 'outside.json');
    await writeFile(outside, 'untouched');
    expect(() => service.report({ sessionId: id, port: 9222 })).toThrow('Invalid browser live view session.');
    expect(() => service.withdraw({ sessionId: id })).toThrow('Invalid browser live view session.');
    await instance.dispose();
    expect(await readFile(outside, 'utf8')).toBe('untouched');
    expect(await readdir(path)).toEqual([]);
  });

  it('removes leftover reports and temp files once, without touching unrelated files or new reports', async () => {
    const agentDir = await directory();
    const path = join(agentDir, 'browser-live-view');
    await mkdir(path, { mode: 0o700 });
    await Promise.all([`${otherSessionId}.json`, `${sessionId}.tmp`, 'unrelated.json']
      .map(name => writeFile(join(path, name), '', { mode: 0o600 })));
    const first = await activate(agentDir);
    expect(await readdir(path)).toEqual(['unrelated.json']);
    await first.service.report({ sessionId, port: 9222 });
    const second = await activate(agentDir, otherSessionId);
    await second.service.report({ sessionId: otherSessionId, port: 9223 });
    expect((await readdir(path)).sort()).toEqual([`${otherSessionId}.json`, `${sessionId}.json`, 'unrelated.json']);
    await first.instance.dispose();
    expect((await readdir(path)).sort()).toEqual([`${otherSessionId}.json`, 'unrelated.json']);
    await second.instance.dispose();
  });

  it('keeps records separate for distinct isolated runtime directories', async () => {
    const runtimes = await Promise.all(['first', 'second'].map(async namespaceId =>
      resolveDaemonTarget({ kind: 'isolated', directory: await directory(), namespaceId })));
    const [first, second] = await Promise.all(runtimes.map(async target => {
      await mkdir(target.agentDir, { mode: 0o700 });
      expect(target.agentDir).toBe(join(dirname(target.runtimeDirectory), 'agent'));
      return activate(target.agentDir);
    }));
    await first!.service.report({ sessionId, port: 9222 });
    await second!.service.report({ sessionId, port: 9223 });
    await first!.instance.dispose();
    expect(await readdir(first!.path)).toEqual([]);
    expect(JSON.parse(await readFile(second!.record, 'utf8'))).toEqual({ version: 1, sessionId, port: 9223 });
    await second!.instance.dispose();
  });

  it('rejects symlinked and non-private directories', async () => {
    const agentDir = await directory();
    const target = await directory();
    await writeFile(join(target, `${sessionId}.json`), 'untouched');
    const path = join(agentDir, 'browser-live-view');
    await symlink(target, path, 'dir');
    await expect(provider.create(context(agentDir))).rejects.toThrow('Browser live view requires a private directory.');
    expect(await readFile(join(target, `${sessionId}.json`), 'utf8')).toBe('untouched');
    await rm(path);
    await mkdir(path, { mode: 0o755 });
    await expect(provider.create(context(agentDir))).rejects.toThrow('Browser live view requires a private directory.');
  });

  it('removes the temporary file after a failed rename and accepts the next report', async () => {
    const { instance, service, path, record } = await activate(await directory());
    await mkdir(record);
    await expect(service.report({ sessionId, port: 9222 })).rejects.toThrow();
    expect(await readdir(path)).toEqual([`${sessionId}.json`]);
    await rm(record, { recursive: true });
    await service.report({ sessionId, port: 9223 });
    expect(JSON.parse(await readFile(record, 'utf8'))).toEqual({ version: 1, sessionId, port: 9223 });
    await instance.dispose();
  });
});
