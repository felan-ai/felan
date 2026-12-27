import {
  RUN_HOLD_PENDING_EVENT,
  createUnavailableExtensionUi,
  type AgentRuntime,
  type ExtensionContext,
  type FelanExtensionAPI,
  type ToolDefinition,
} from '@felan-ai/agent-core';
import { EventEmitter } from 'node:events';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { runForegroundCommand } from '../src/foreground.js';
import { createBackgroundBashExtension } from '../src/index.js';
import type { BackgroundBashJob } from '../src/job-store.js';
import { BackgroundBashManager } from '../src/process-manager.js';

vi.mock('../src/foreground.js', async importOriginal => ({
  ...await importOriginal<typeof import('../src/foreground.js')>(),
  runForegroundCommand: vi.fn(),
}));

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
  vi.restoreAllMocks();
  vi.mocked(runForegroundCommand).mockReset();
});

describe('foreground bash routing', () => {
  it.each([
    { config: undefined, timeout: undefined, expected: 120_000 },
    { config: 4.5, timeout: undefined, expected: 4_500 },
    { config: 4.5, timeout: 0.25, expected: 250 },
    { config: undefined, timeout: 120, expected: 120_000 },
    { config: undefined, timeout: 120.5, expected: 120_000 },
    { config: undefined, timeout: 180_000, expected: 120_000 },
    { config: undefined, timeout: Number.MAX_VALUE, expected: 120_000 },
    { config: 1_200, timeout: undefined, expected: 1_200_000 },
    { config: 1_200, timeout: 900, expected: 900_000 },
    { config: 1_200, timeout: 180_000, expected: 1_200_000 },
  ])('passes the resolved timeout $expected for config $config and timeout $timeout to the foreground runner', async ({ config, timeout, expected }) => {
    const f = await fixture({ config });
    const command = "export RTK_DB_PATH='/tmp/rtk.db'; rtk git status";
    const controller = new AbortController();
    const result = await f.bash({ command, ...(timeout === undefined ? {} : { timeout }) }, controller.signal);
    expect(runForegroundCommand).toHaveBeenCalledExactlyOnceWith(expect.any(BackgroundBashManager), f.runtime,
      expect.objectContaining({ root: '/storage' }), command, { timeoutMs: expected, noticeSession: 'session-1', signal: controller.signal });
    expect(result.details).toEqual({ background: false, exitCode: 0, truncated: false });
    expect(f.start).not.toHaveBeenCalled();
  });

  it('starts timeout: 0 in the background without a foreground wait', async () => {
    const f = await fixture();
    const job = { meta: { id: 'bash-20261126000000-abcdef', command: 'command' }, status: { status: 'running' } } as unknown as BackgroundBashJob;
    f.start.mockResolvedValue(job);
    const result = await f.bash({ command: 'command', timeout: 0 });
    expect(f.start).toHaveBeenCalledExactlyOnceWith('command', { noticeSession: 'session-1' });
    expect(runForegroundCommand).not.toHaveBeenCalled();
    expect(result.details).toMatchObject({ background: true, id: job.meta.id });
  });

  it.each([
    { config: undefined, cap: '120' },
    { config: 45, cap: '45' },
  ])('documents the timeout unit and the configured cap $cap without rejecting larger values', async ({ config, cap }) => {
    const f = await fixture({ config });
    const bash = f.tools.get('bash')!;
    const timeout = (bash.parameters as { properties: { timeout: { description: string; maximum?: number } } }).properties.timeout;
    expect(timeout.description).toContain('Seconds, not milliseconds');
    expect(timeout.description).toContain(`Defaults to and is capped at ${cap};`);
    expect(timeout.maximum).toBeUndefined();
    expect(bash.promptGuidelines).toContainEqual(expect.stringContaining(`timeout in seconds, at most ${cap},`));
  });

  it('starts a command in the background when the configured cap is 0, whatever timeout it passes', async () => {
    const f = await fixture({ config: 0 });
    const job = { meta: { id: 'bash-20261126000000-abcdef', command: 'command' }, status: { status: 'running' } } as unknown as BackgroundBashJob;
    f.start.mockResolvedValue(job);
    const result = await f.bash({ command: 'command', timeout: 30 });
    expect(f.start).toHaveBeenCalledExactlyOnceWith('command', { noticeSession: 'session-1' });
    expect(runForegroundCommand).not.toHaveBeenCalled();
    expect(result.details).toMatchObject({ background: true, id: job.meta.id });
  });

  it('waits the full timeout above the cap for an interactive command', async () => {
    const f = await fixture();
    const job = { meta: { id: 'bash-20261126000000-abcdef' }, status: { status: 'completed', exitCode: 0 } } as unknown as BackgroundBashJob;
    vi.spyOn(BackgroundBashManager.prototype, 'startInteractive').mockResolvedValue({ job, process: {} } as never);
    const read = vi.spyOn(BackgroundBashManager.prototype, 'readInteractive').mockResolvedValue({ running: false, output: 'done' } as never);
    vi.spyOn(BackgroundBashManager.prototype, 'get').mockResolvedValue(job);
    const result = await f.bash({ command: 'command', tty: true, timeout: 180_000 });
    expect(read.mock.calls[0]![1]).toBeGreaterThan(179_000_000);
    expect(runForegroundCommand).not.toHaveBeenCalled();
    expect(result.content[0]).toMatchObject({ text: 'Exit: 0\n\ndone' });
  });

  it('passes a wait_background_bash timeout above the cap through unchanged', async () => {
    const f = await fixture();
    const job = { meta: { id: 'bash-20261126000000-abcdef', command: 'command' }, status: { status: 'running' } } as unknown as BackgroundBashJob;
    const wait = vi.spyOn(BackgroundBashManager.prototype, 'wait').mockResolvedValue({ job, timedOut: true });
    await f.tools.get('wait_background_bash')!.execute('test-wait', { id: job.meta.id, timeout: 180_000 }, undefined, undefined,
      f.ctx as Parameters<ToolDefinition['execute']>[4]);
    expect(wait).toHaveBeenCalledExactlyOnceWith(job.meta.id, 180_000, undefined, expect.any(Function));
  });

  it('returns from wait_background_bash while a host restart waits for the step, and waits again once it is cancelled', async () => {
    const f = await fixture();
    const job = { meta: { id: 'bash-20261126000000-abcdef', command: 'command' }, status: { status: 'running' } } as unknown as BackgroundBashJob;
    vi.spyOn(BackgroundBashManager.prototype, 'get').mockResolvedValue(job);
    const wait = (timeout: number) => f.tools.get('wait_background_bash')!.execute('test-wait', { id: job.meta.id, timeout }, undefined, undefined,
      f.ctx as Parameters<ToolDefinition['execute']>[4]);
    const running = wait(600);
    const hold = new AbortController();
    f.events.emit(RUN_HOLD_PENDING_EVENT, { signal: hold.signal });
    expect(await running).toMatchObject({ content: [{ text: expect.stringContaining('still running') }], details: { timedOut: true } });
    // A wait that the same step starts later must not block the restart either.
    expect(await wait(600)).toMatchObject({ details: { timedOut: true } });

    hold.abort();
    const started = performance.now();
    expect(await wait(0.2)).toMatchObject({ details: { timedOut: true } });
    expect(performance.now() - started).toBeGreaterThan(150);
  });

  it('formats a truncated foreground result without a spill path or exit code', async () => {
    const f = await fixture();
    vi.mocked(runForegroundCommand).mockResolvedValue({ kind: 'exited', output: '', signal: 'SIGTERM', truncated: true });
    const result = await f.bash({ command: 'command' });
    expect(result).toEqual({
      content: [{ type: 'text', text: 'Exit: SIGTERM\n\n(no output)\n\n[Output truncated to the last 2000 lines / 50 KB]' }],
      details: { background: false, signal: 'SIGTERM', truncated: true },
    });
  });

  it('returns a job promoted at the deadline as a background process', async () => {
    const f = await fixture();
    const job = {
      meta: { id: 'bash-20261126000000-abcdef', command: 'command', cwd: '/workspace', jobDir: '/storage/job', logPath: '/storage/job/output.log',
        infoPath: '/storage/job/info.json', startedAt: 1, pid: 42 },
      status: { status: 'running', startedAt: 1, updatedAt: 1, pid: 42 },
    } as unknown as BackgroundBashJob;
    vi.mocked(runForegroundCommand).mockResolvedValue({ kind: 'timeout', job });
    const result = await f.bash({ command: 'command' });
    expect(result.details).toMatchObject({ background: true, id: job.meta.id, status: 'running', pid: 42 });
    expect(result.content[0]).toMatchObject({ text: expect.stringContaining('Started background process.') });
    expect(f.start).not.toHaveBeenCalled();
  });

  it('stops a background start cancelled during launch and settles its notice', async () => {
    const f = await fixture();
    const controller = new AbortController();
    const job = { meta: { id: 'bash-20261126000000-abcdef' }, status: { status: 'running' } } as unknown as BackgroundBashJob;
    f.start.mockImplementation(async () => { controller.abort(); return job; });
    const stop = vi.spyOn(BackgroundBashManager.prototype, 'stop').mockResolvedValue(job);
    const settle = vi.spyOn(BackgroundBashManager.prototype, 'settleNotice').mockResolvedValue(true);
    await expect(f.bash({ command: 'command', background: true }, controller.signal)).rejects.toThrow('Command cancelled');
    expect(f.start).toHaveBeenCalledWith('command', { noticeSession: 'session-1' });
    expect(stop).toHaveBeenCalledWith(job.meta.id);
    expect(settle).toHaveBeenCalledWith(job.meta.id, 'session-1');
  });

  it('rejects an already-cancelled call before starting a process', async () => {
    const f = await fixture();
    const controller = new AbortController();
    controller.abort();
    await expect(f.bash({ command: 'command' }, controller.signal)).rejects.toThrow('Command cancelled');
    expect(runForegroundCommand).not.toHaveBeenCalled();
    expect(f.start).not.toHaveBeenCalled();
  });

  it('leaves stock bash active when the runtime has no in-process shell service', async () => {
    const f = await fixture({ processes: false });
    expect(f.tools.size).toBe(0);
    expect(f.shell).not.toHaveBeenCalled();
  });
});

async function fixture(options: { config?: number | undefined; processes?: boolean } = {}) {
  const tools = new Map<string, ToolDefinition>();
  const handlers = new Map<string, (event: unknown, ctx: ExtensionContext) => unknown>();
  const start = vi.spyOn(BackgroundBashManager.prototype, 'start');
  const shell = vi.fn(async () => ({ code: 0, stdout: '', stderr: '', killed: false }));
  const runtime = {
    cwd: '/workspace', shell,
    storage: () => ({ root: '/storage', mkdir: async () => {}, listFiles: async () => [] }),
    ...(options.processes === false ? {} : { processes: { startShell: vi.fn() } }),
  } as unknown as AgentRuntime;
  let activeTools = ['bash'];
  const events = new EventEmitter();
  const pi = {
    runtime, events, ui: createUnavailableExtensionUi(),
    config: { foregroundTimeoutSeconds: options.config },
    registerShortcut() {}, registerCommand() {}, registerMessageRenderer() {}, sendMessage() {},
    registerTool(tool: ToolDefinition) { tools.set(tool.name, tool); },
    getActiveTools: () => activeTools,
    setActiveTools: (names: string[]) => { activeTools = names; },
    on(name: string, handler: (event: unknown, ctx: ExtensionContext) => unknown) { handlers.set(name, handler); },
  } as unknown as FelanExtensionAPI;
  const ctx = { mode: 'print', cwd: runtime.cwd, sessionManager: { getSessionId: () => 'session-1' } } as unknown as ExtensionContext;
  await createBackgroundBashExtension()(pi);
  cleanups.push(async () => { await handlers.get('session_shutdown')?.({ reason: 'shutdown' }, ctx); });
  vi.mocked(runForegroundCommand).mockResolvedValue({ kind: 'exited', output: 'output', exitCode: 0, truncated: false });
  await handlers.get('session_start')?.({}, ctx);
  return {
    runtime, tools, start, shell, ctx, events,
    bash: (params: Record<string, unknown>, signal?: AbortSignal) => tools.get('bash')!.execute(
      'test-bash', params, signal, undefined, ctx as Parameters<ToolDefinition['execute']>[4],
    ),
  };
}
