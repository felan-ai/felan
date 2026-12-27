import { EventEmitter } from 'node:events';
import { mkdir, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import {
  HostAgentRuntime,
  createUnavailableExtensionUi,
  type AgentRuntime,
  type ExtensionContext,
  type FelanExtensionAPI,
  type ToolDefinition,
} from '@felan-ai/agent-core';
import { Check } from 'typebox/value';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { runForegroundCommand } from '../src/foreground.js';
import { createBackgroundBashExtension, type BackgroundBashDetails, type BackgroundBashJob } from '../src/index.js';
import { withOwnedTerminals } from './owned-terminals.js';

// Pass-through spy: real live processes run, and each call records the foreground wait the tool passed.
vi.mock('../src/foreground.js', async importOriginal => {
  const original = await importOriginal<typeof import('../src/foreground.js')>();
  return { ...original, runForegroundCommand: vi.fn(original.runForegroundCommand) };
});

const TEST_TIMEOUT_MS = 30_000;
type ToolResult = { content: Array<{ type: string; text?: string }>; details?: unknown };
type Message = Parameters<FelanExtensionAPI['sendMessage']>[0];
type Handler = (event: unknown, ctx: ExtensionContext) => unknown;

afterEach(() => { vi.mocked(runForegroundCommand).mockClear(); });

function waitedMs(): number[] {
  return vi.mocked(runForegroundCommand).mock.calls.map(call => (call[4] as { timeoutMs: number }).timeoutMs);
}

function text(result: ToolResult): string {
  return result.content.filter(item => item.type === 'text').map(item => item.text ?? '').join('\n');
}

async function timed<T>(promise: Promise<T>): Promise<{ value: T; ms: number }> {
  const started = performance.now();
  const value = await promise;
  return { value, ms: performance.now() - started };
}

async function withLive(config: number | undefined, run: (f: {
  runtime: AgentRuntime;
  tools: Map<string, ToolDefinition>;
  call(name: string, params: Record<string, unknown>): Promise<ToolResult>;
  messages: Message[];
  firstCompletion: Promise<Message>;
}) => Promise<void>): Promise<void> {
  const root = await mkdtemp(join(tmpdir(), 'foreground-cap-'));
  const cwd = join(root, 'workspace');
  await Promise.all(['workspace', 'session', 'agent'].map(dir => mkdir(join(root, dir), { recursive: true })));
  const owned = withOwnedTerminals(new HostAgentRuntime(cwd, { sessionStorageRoot: join(root, 'session'), agentStorageRoot: join(root, 'agent') }));
  const runtime = owned.runtime;
  const tools = new Map<string, ToolDefinition>();
  const handlers = new Map<string, Handler[]>();
  const messages: Message[] = [];
  let completed!: (message: Message) => void;
  const firstCompletion = new Promise<Message>(resolve => { completed = resolve; });
  const ctx = { mode: 'print', cwd, sessionManager: { getSessionId: () => 'verify-session' } } as unknown as ExtensionContext;
  const emit = async (name: string, event: unknown) => { for (const handler of handlers.get(name) ?? []) await handler(event, ctx); };
  let activeTools: string[] = [];
  const pi = {
    runtime, events: new EventEmitter(), ui: createUnavailableExtensionUi(),
    config: config === undefined ? {} : { foregroundTimeoutSeconds: config },
    registerShortcut() {}, registerCommand() {}, registerMessageRenderer() {},
    registerTool(tool: ToolDefinition) { tools.set(tool.name, tool); },
    sendMessage(message: Message) {
      messages.push(message); completed(message);
      void emit('message_end', { type: 'message_end', message: { role: 'custom', ...message, timestamp: Date.now() } })
        .then(() => emit('agent_end', { type: 'agent_end', messages: [] }));
    },
    getActiveTools: () => activeTools,
    setActiveTools: (names: string[]) => { activeTools = names; },
    on(name: string, handler: Handler) { handlers.set(name, [...(handlers.get(name) ?? []), handler]); },
  } as unknown as FelanExtensionAPI;
  let callId = 0;
  try {
    await createBackgroundBashExtension()(pi);
    await emit('session_start', {});
    await run({
      runtime, tools, messages, firstCompletion,
      call: (name, params) => tools.get(name)!.execute(`verify-${++callId}`, params, undefined, undefined,
        ctx as Parameters<ToolDefinition['execute']>[4]) as Promise<ToolResult>,
    });
  } finally {
    await emit('session_shutdown', { reason: 'shutdown' });
    await owned.shutdown();
    await rm(root, { recursive: true, force: true });
  }
}

const GATED = "printf 'before\\n'; while [ ! -f continue ]; do sleep 0.02; done; printf 'after\\n'";

describe('foreground timeout schema and guidance', () => {
  it.each([
    { config: undefined, cap: '120' },
    { config: 45, cap: '45' },
    { config: 0.5, cap: '0.5' },
  ])('timeout description says seconds and states the configured maximum $cap', async ({ config, cap }) => {
    await withLive(config, async ({ tools }) => {
      const bash = tools.get('bash')!;
      const schema = bash.parameters as { properties: { timeout: { description: string; maximum?: number } } };
      const description = schema.properties.timeout.description;
      expect(description).toMatch(/seconds/i);
      expect(description).toMatch(/not milliseconds/i);
      expect(description).toContain(cap);
      expect(description).not.toContain(config === undefined ? '45' : '120');
      expect(schema.properties.timeout.maximum).toBeUndefined();
      expect(Check(bash.parameters, { command: 'x', timeout: 180_000 })).toBe(true);
      expect(bash.promptGuidelines?.join('\n')).toContain(`at most ${cap}`);
    });
  });
});

describe('live foreground timeout cap', () => {
  it('promotes timeout 180000 after the configured 0.5 s, keeps the job running, and delivers its finish notice', async () => {
    await withLive(0.5, async ({ runtime, call, messages, firstCompletion }) => {
      const { value: result, ms } = await timed(call('bash', { command: GATED, timeout: 180_000 }));
      const details = result.details as BackgroundBashDetails;
      expect(waitedMs()).toEqual([500]);
      expect(ms).toBeGreaterThanOrEqual(450);
      expect(details).toMatchObject({ background: true, id: expect.any(String), status: 'running' });
      expect(text(result)).toContain('Started background process.');

      await delay(700);
      const list = await call('list_background_bash', {});
      const listed = (list.details as { jobs: BackgroundBashJob[] }).jobs.find(job => job.meta.id === details.id);
      expect(listed?.status.status).toBe('running');
      expect(messages).toEqual([]);

      await runtime.writeFile('continue', new Uint8Array());
      const notice = await Promise.race([firstCompletion, delay(8_000).then(() => { throw new Error('no finish notice'); })]);
      expect(notice).toMatchObject({ details: { job: { id: details.id, status: 'completed', exitCode: 0 } } });
      const output = text(await call('read_background_bash', { id: details.id }));
      expect(output).toContain('before\nafter');
    });
  }, TEST_TIMEOUT_MS);

  it('passes a timeout below the cap through: 0.3 s promotes after ~0.3 s with config 1', async () => {
    await withLive(1, async ({ runtime, call, firstCompletion }) => {
      const result = await call('bash', { command: GATED, timeout: 0.3 });
      expect(waitedMs()).toEqual([300]);
      expect(result.details).toMatchObject({ background: true });
      await runtime.writeFile('continue', new Uint8Array());
      await Promise.race([firstCompletion, delay(8_000).then(() => { throw new Error('no finish notice'); })]);
    });
  }, TEST_TIMEOUT_MS);

  it('starts timeout 0 in the background immediately without a foreground wait', async () => {
    await withLive(undefined, async ({ runtime, call, firstCompletion }) => {
      const result = await call('bash', { command: GATED, timeout: 0 });
      expect(runForegroundCommand).not.toHaveBeenCalled();
      expect(result.details).toMatchObject({ background: true, status: 'running' });
      await runtime.writeFile('continue', new Uint8Array());
      await Promise.race([firstCompletion, delay(8_000).then(() => { throw new Error('no finish notice'); })]);
    });
  }, TEST_TIMEOUT_MS);

  it.each([
    { timeout: undefined, expected: 120_000 },
    { timeout: 60, expected: 60_000 },
    { timeout: 120, expected: 120_000 },
    { timeout: 180_000, expected: 120_000 },
  ])('default config (no foregroundTimeoutSeconds): timeout $timeout waits $expected ms and a quick command returns in the foreground', async ({ timeout, expected }) => {
    await withLive(undefined, async ({ call }) => {
      const result = await call('bash', { command: "printf 'ok'", ...(timeout === undefined ? {} : { timeout }) });
      expect(waitedMs()).toEqual([expected]);
      expect(text(result)).toBe('Exit: 0\n\nok');
      expect(result.details).toEqual({ background: false, exitCode: 0, truncated: false });
    });
  }, TEST_TIMEOUT_MS);
});

describe('uncapped interactive and wait timeouts', () => {
  it('an interactive tty call with timeout 180000 is not capped by a 0.3 s foregroundTimeoutSeconds', async () => {
    await withLive(0.3, async ({ call }) => {
      const { value: result, ms } = await timed(call('bash', { command: "sleep 1.5; printf 'tty-done\\n'", tty: true, timeout: 180_000 }));
      expect(ms).toBeGreaterThanOrEqual(1_400);
      expect(text(result)).toMatch(/^Exit: 0/);
      expect(text(result)).toContain('tty-done');
      expect(result.details).not.toMatchObject({ background: true });
      expect(runForegroundCommand).not.toHaveBeenCalled();
    });
  }, TEST_TIMEOUT_MS);

  it('wait_background_bash with timeout 180000 is not capped by a 0.3 s foregroundTimeoutSeconds', async () => {
    await withLive(0.3, async ({ call }) => {
      const started = await call('bash', { command: "sleep 1.5; printf 'bg-done\\n'", background: true });
      const id = (started.details as BackgroundBashDetails).id;
      const { value: waited, ms } = await timed(call('wait_background_bash', { id, timeout: 180_000 }));
      const details = waited.details as { job: BackgroundBashJob; timedOut: boolean };
      expect(ms).toBeGreaterThanOrEqual(1_000);
      expect(details.timedOut).toBe(false);
      expect(details.job.status).toMatchObject({ status: 'completed', exitCode: 0 });
    });
  }, TEST_TIMEOUT_MS);

  it('a wait_background_bash timeout below the job runtime still times out without killing the job', async () => {
    await withLive(undefined, async ({ runtime, call, firstCompletion }) => {
      const started = await call('bash', { command: GATED, background: true });
      const id = (started.details as BackgroundBashDetails).id;
      const waited = await call('wait_background_bash', { id, timeout: 0.4 });
      const details = waited.details as { job: BackgroundBashJob; timedOut: boolean };
      expect(details.timedOut).toBe(true);
      expect(details.job.status.status).toBe('running');
      await runtime.writeFile('continue', new Uint8Array());
      const notice = await Promise.race([firstCompletion, delay(8_000).then(() => { throw new Error('no finish notice'); })]);
      expect(notice).toMatchObject({ details: { job: { id, status: 'completed', exitCode: 0 } } });
    });
  }, TEST_TIMEOUT_MS);
});

