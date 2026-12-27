import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  createSilentLogger,
  getExtensionConfigDefinition,
  resolveExtensionConfigs,
  type AgentRuntime,
  type FelanExtensionAPI,
} from '@felan-ai/agent-core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import extension, { CLAUDE_CODE_CONFIG, claudeCodeSettingsFromConfig } from '../src/index.js';
import { __test as bridgeTest } from '../src/bridge/index.js';
import { sessionCwdFor, setSessionCwdOverride } from '../src/bridge/session-cwd.js';

type Command = Parameters<FelanExtensionAPI['registerCommand']>[1];
type Provider = Parameters<FelanExtensionAPI['registerProvider']>[1];
type Stream = NonNullable<Provider['streamSimple']>;
const fake = fileURLToPath(new URL('./fixtures/fake-claude.mjs', import.meta.url));
const directories: string[] = [];
const shutdowns: Array<() => Promise<void>> = [];

afterEach(async () => {
  for (const shutdown of shutdowns.splice(0)) await shutdown();
  bridgeTest.resetSharedSession();
  bridgeTest.resetSupportedModels();
  setSessionCwdOverride(undefined);
  vi.unstubAllEnvs();
  await Promise.all(directories.splice(0).map(directory => rm(directory, { recursive: true, force: true })));
});

async function fixture(kind: AgentRuntime['kind'] = 'host', installed = false, config: Record<string, unknown> = {}) {
  const root = await mkdtemp(join(tmpdir(), 'felan-claude-extension-'));
  directories.push(root);
  const storage = {
    root,
    readFile: vi.fn(),
    writeFile: vi.fn(),
    mkdir: vi.fn((path: string) => mkdir(join(root, path), { recursive: true })),
  };
  const logger = { ...createSilentLogger(), debug: vi.fn(), warn: vi.fn(), error: vi.fn() };
  const runtime = {
    kind, cwd: root, logger, storage: vi.fn(() => storage), exec: vi.fn(),
  } as unknown as AgentRuntime;
  const commands = new Map<string, Command>();
  const providers = new Map<string, Provider>();
  const handlers = new Map<string, Array<(event: unknown, context: unknown) => unknown>>();
  const notify = vi.fn();
  const pi = {
    runtime,
    agentDir: root,
    config: { ...(installed ? { pathToClaudeCodeExecutable: fake } : {}), ...config },
    ui: { notify },
    registerCommand: (name: string, command: Command) => commands.set(name, command),
    registerProvider: (name: string, provider: Provider) => providers.set(name, provider),
    on: (name: string, handler: (event: unknown, context: unknown) => unknown) => {
      handlers.set(name, [...(handlers.get(name) ?? []), handler]);
    },
  } as unknown as FelanExtensionAPI;
  await extension(pi);
  const ctx = { sessionManager: { getSessionId: () => root }, cwd: root, ui: {} };
  async function emit(event: string, message: unknown) {
    for (const handler of handlers.get(event) ?? []) await handler(message, ctx);
  }
  shutdowns.push(() => emit('session_shutdown', {}));
  return {
    runtime, root, storage, logger, commands, providers, handlers, notify, emit,
    status: () => commands.get('claude-code')!.handler('status', {} as Parameters<Command['handler']>[1]),
  };
}

describe('Claude Code configuration', () => {
  it('associates the definition without requiring an installation service', () => {
    expect(getExtensionConfigDefinition(extension)).toBe(CLAUDE_CODE_CONFIG);
    expect(extension).not.toHaveProperty('serviceRequirements');
    expect(CLAUDE_CODE_CONFIG).toMatchObject({ id: 'claude-code', title: 'Claude Code' });
  });

  it('declares native thinking updates for per-turn effort models', () => {
    const { supportsNativeThinkingUpdates } = extension.execution();
    expect(supportsNativeThinkingUpdates({ provider: 'claude-code', id: 'claude-opus-5-5', reasoning: true })).toBe(true);
    expect(supportsNativeThinkingUpdates({ provider: 'claude-code', id: 'claude-opus-4-8', reasoning: true })).toBe(false);
  });

  it('resolves all documented defaults and omits the optional executable', () => {
    const resolved = resolveExtensionConfigs([CLAUDE_CODE_CONFIG]).get('claude-code')!;
    const defaults = {
      plan: 'pro',
      longContextExtraUsage: false,
      forceTwoHundredK: [],
      strictMcpConfig: true,
      autoMemoryEnabled: false,
      inheritAnthropicEnvironment: false,
    };
    expect(resolved).toEqual(defaults);
    expect(claudeCodeSettingsFromConfig(resolved)).toEqual(defaults);
    expect(claudeCodeSettingsFromConfig({})).toEqual(defaults);
  });

  it('maps validated settings without sharing the model array', () => {
    const values = {
      plan: 'max',
      longContextExtraUsage: true,
      forceTwoHundredK: ['claude-opus-4-6'],
      strictMcpConfig: false,
      autoMemoryEnabled: true,
      pathToClaudeCodeExecutable: '/opt/claude/bin/claude',
      inheritAnthropicEnvironment: true,
    };
    const settings = claudeCodeSettingsFromConfig(values);
    expect(settings).toEqual(values);
    expect(settings.forceTwoHundredK).not.toBe(values.forceTwoHundredK);
  });

  it.each([
    ['plan', 'team', 'must be one of: pro, max'],
    ['longContextExtraUsage', 'true', 'must be a boolean'],
    ['forceTwoHundredK', 'claude-opus-4-6', 'must be an array of strings'],
    ['forceTwoHundredK', [42], 'must be an array of strings'],
    ['forceTwoHundredK', null, 'must be an array of strings'],
    ['strictMcpConfig', 1, 'must be a boolean'],
    ['autoMemoryEnabled', null, 'must be a boolean'],
    ['pathToClaudeCodeExecutable', 'bin/claude', 'must be an absolute path'],
    ['pathToClaudeCodeExecutable', '~/bin/claude', 'must be an absolute path'],
    ['pathToClaudeCodeExecutable', '', 'must be an absolute path'],
    ['pathToClaudeCodeExecutable', 1, 'must be a string'],
    ['pathToClaudeCodeExecutable', '/bin/claude\0', 'must be an absolute path'],
    ['inheritAnthropicEnvironment', 'false', 'must be a boolean'],
    ['unknown', true, 'contains unknown field'],
  ])('rejects invalid %s: %j', (field, value, message) => {
    expect(() => claudeCodeSettingsFromConfig({ [field]: value })).toThrow(message);
  });
});

describe('Claude Code extension activation', () => {
  it.each(['host', 'docker'] as const)('registers only the command when no CLI is available (%s)', async (kind) => {
    const h = await fixture(kind);
    expect([...h.commands.keys()]).toEqual(['claude-code']);
    expect(h.providers.size).toBe(0);
    expect(h.handlers.size).toBe(0);
    const log = process.platform === 'win32' ? h.logger.warn : h.logger.debug;
    expect(log).toHaveBeenCalledWith(
      { reason: expect.stringContaining(process.platform === 'win32' ? 'macOS and Linux only' : 'not found on PATH') },
      'Claude Code provider not registered: CLI unavailable',
    );
    expect(h.logger.error).not.toHaveBeenCalled();
    expect(h.storage.readFile).not.toHaveBeenCalled();
    expect(h.storage.writeFile).not.toHaveBeenCalled();
    expect(h.storage.mkdir).not.toHaveBeenCalled();
    expect(h.runtime.exec).not.toHaveBeenCalled();
    await h.status();
    expect(h.notify).toHaveBeenLastCalledWith({ text: expect.stringContaining('Provider: not registered'), level: 'warning' });
  });

  it.skipIf(process.platform === 'win32')('creates a host-local directory for a remote workspace', async () => {
    const h = await fixture('daytona', true);
    expect(h.providers.has('claude-code')).toBe(true);
    expect(h.runtime.storage).toHaveBeenCalledWith('agent');
    expect(h.storage.mkdir).toHaveBeenCalledWith('claude-code/workspace', { recursive: true });
    expect(sessionCwdFor('unknown-session')).toBe(join(h.root, 'claude-code', 'workspace'));
    expect(h.logger.warn).not.toHaveBeenCalled();
    expect(h.logger.error).not.toHaveBeenCalled();
    expect(h.runtime.exec).not.toHaveBeenCalled();
  });

  it.skipIf(process.platform === 'win32')('registers the installed CLI models with the resolved plan settings', async () => {
    const h = await fixture('host', true, {
      plan: 'max', longContextExtraUsage: true, forceTwoHundredK: ['claude-opus-4-6'],
    });
    const provider = h.providers.get('claude-code')!;
    expect(provider).toMatchObject({ api: 'claude-code', baseUrl: 'claude-code' });
    expect(provider.models.map(model => model.id)).toEqual(['claude-opus-5-5', 'claude-opus-4-6']);
    expect(provider.models.every(model => model.cost.input > 0 && model.cost.output > 0)).toBe(true);
    const opus = provider.models.find(model => model.id === 'claude-opus-4-6');
    expect(opus && 'contextWindow' in opus ? opus.contextWindow : undefined).toBe(200_000);
    expect(h.logger.warn).not.toHaveBeenCalled();
    expect(h.logger.error).not.toHaveBeenCalled();
    expect(h.storage.readFile).not.toHaveBeenCalled();
    expect(h.storage.mkdir).not.toHaveBeenCalled();
    expect(h.runtime.exec).not.toHaveBeenCalled();
    await h.emit('session_start', { reason: 'new' });
    expect(sessionCwdFor(h.root)).toBe(h.root);
    await h.status();
    expect(h.notify).toHaveBeenLastCalledWith({
      text: [
        `Claude Code: ${fake} (2.1.332)`, 'Models: available', 'Provider: registered',
        'plan=max', 'longContextExtraUsage=true', 'forceTwoHundredK=["claude-opus-4-6"]',
      ].join('\n'),
      level: 'info',
    });
  });

  it.skipIf(process.platform === 'win32')('reports missing models without assuming sign-in state and retries after reload', async () => {
    vi.stubEnv('FAKE_CLAUDE_MODE', 'no-models');
    const h = await fixture('host', true);
    expect(h.providers.size).toBe(0);
    expect(h.handlers.size).toBe(0);
    expect(h.logger.warn).toHaveBeenCalledWith(
      { error: 'Claude Code did not list any models' }, expect.stringContaining('Claude Code did not list its models'),
    );
    expect(h.logger.error).not.toHaveBeenCalled();
    await h.status();
    expect(h.notify).toHaveBeenLastCalledWith({
      text: expect.stringContaining('Claude Code is installed but did not list its models, which usually means it is not signed in. Run `claude`, sign in, then run `/reload` in Felan.\nProvider: not registered'),
      level: 'warning',
    });
    vi.stubEnv('FAKE_CLAUDE_MODE', undefined);
    expect((await fixture('host', true)).providers.has('claude-code')).toBe(true);
  });

  it.skipIf(process.platform === 'win32')('registers no models while signed out, although Claude Code still lists some, and registers them after a sign-in', async () => {
    vi.stubEnv('FAKE_CLAUDE_LOGIN', '');
    const h = await fixture('host', true);
    expect(h.providers.size).toBe(0);
    await h.status();
    expect(h.notify).toHaveBeenLastCalledWith({
      text: expect.stringContaining('Claude Code is not signed in. Run `claude`, sign in, then run `/reload` in Felan.\nProvider: not registered'),
      level: 'warning',
    });
    vi.stubEnv('FAKE_CLAUDE_LOGIN', undefined);
    expect((await fixture('host', true)).providers.has('claude-code')).toBe(true);
  });

  it.skipIf(process.platform === 'win32')('asks for the models again only when the login changes', async () => {
    const root = await mkdtemp(join(tmpdir(), 'felan-claude-login-'));
    directories.push(root);
    const log = join(root, 'calls.jsonl');
    vi.stubEnv('FAKE_CLAUDE_RECORD', log);
    const listings = async () => (await readFile(log, 'utf8')).split('\n').filter(line => line.includes('"--print"')).length;
    await fixture('host', true);
    await fixture('host', true);
    expect(await listings()).toBe(1);
    vi.stubEnv('FAKE_CLAUDE_LOGIN', 'other@example.invalid');
    await fixture('host', true);
    expect(await listings()).toBe(2);
    vi.stubEnv('CLAUDE_CODE_OAUTH_TOKEN', 'another-team-fixture');
    await fixture('host', true);
    expect(await listings()).toBe(3);
  });

  describe.skipIf(process.platform === 'win32')('with a recorded sign-in', () => {
    let log: string;
    let state: string;
    const signIn = (account: Record<string, unknown> | undefined, other = {}) =>
      writeFile(state, JSON.stringify({ ...other, ...(account ? { oauthAccount: account } : {}) }));
    const checks = async () => (await readFile(log, 'utf8')).split('\n').filter(line => line.includes('["auth","status"]')).length;

    beforeEach(async () => {
      const root = await mkdtemp(join(tmpdir(), 'felan-claude-account-'));
      directories.push(root);
      log = join(root, 'calls.jsonl');
      state = join(root, '.claude.json');
      vi.stubEnv('FAKE_CLAUDE_RECORD', log);
      vi.stubEnv('CLAUDE_CONFIG_DIR', root);
    });

    it('checks the login once while the account stays the same', async () => {
      await signIn({ accountUuid: 'a', organizationUuid: 'team' }, { numStartups: 1 });
      await fixture('host', true);
      await signIn({ accountUuid: 'a', organizationUuid: 'team', profileFetchedAt: 2 }, { numStartups: 2 });
      expect((await fixture('host', true)).providers.has('claude-code')).toBe(true);
      expect(await checks()).toBe(1);
    });

    it('checks again after an account switch, a plan change and a sign-out', async () => {
      await signIn({ accountUuid: 'a', organizationUuid: 'team' });
      await fixture('host', true);
      await signIn({ accountUuid: 'b', organizationUuid: 'team' });
      await fixture('host', true);
      expect(await checks()).toBe(2);
      await signIn({ accountUuid: 'b', organizationUuid: 'team', organizationType: 'claude_max' });
      await fixture('host', true);
      expect(await checks()).toBe(3);

      await signIn(undefined);
      vi.stubEnv('FAKE_CLAUDE_LOGIN', '');
      expect((await fixture('host', true)).providers.size).toBe(0);
      expect(await checks()).toBe(4);
    });

    it('checks every time while signed out or without a recorded account', async () => {
      await signIn({ accountUuid: 'a' });
      vi.stubEnv('FAKE_CLAUDE_LOGIN', '');
      await fixture('host', true);
      await fixture('host', true);
      expect(await checks()).toBe(2);
      vi.stubEnv('FAKE_CLAUDE_LOGIN', undefined);
      await signIn(undefined);
      await fixture('host', true);
      await fixture('host', true);
      expect(await checks()).toBe(4);
    });

    it('checks again after ten minutes', async () => {
      await signIn({ accountUuid: 'a' });
      await fixture('host', true);
      const now = Date.now();
      const clock = vi.spyOn(Date, 'now').mockReturnValue(now + 10 * 60_000);
      try { await fixture('host', true); } finally { clock.mockRestore(); }
      expect(await checks()).toBe(2);
    });
  });

  it.skipIf(process.platform === 'win32')('still lists the models when Claude Code cannot report its login', async () => {
    vi.stubEnv('FAKE_CLAUDE_LOGIN', 'unsupported');
    expect((await fixture('host', true)).providers.has('claude-code')).toBe(true);
  });

  it.skipIf(process.platform === 'win32')('keeps the provider unregistered and reports incompatible options', async () => {
    vi.stubEnv('FAKE_CLAUDE_REJECT_FLAG', '--tools');
    const h = await fixture('host', true);
    const diagnostic = 'Claude Code 2.1.332 did not accept Felan\'s options: error: unknown option \'--tools\'.\n'
      + 'Claude models are unavailable in Felan until this is fixed. Other providers still work.\n'
      + 'Please report it: https://github.com/felan-ai/felan/issues/new';
    expect(h.providers.size).toBe(0);
    expect(h.logger.warn).toHaveBeenCalledWith({ error: diagnostic }, expect.stringContaining('not registered'));
    await h.status();
    expect(h.notify).toHaveBeenLastCalledWith({
      text: [
        `Claude Code: ${fake} (2.1.332)`, diagnostic, 'Provider: not registered',
        'plan=pro', 'longContextExtraUsage=false', 'forceTwoHundredK=[]',
      ].join('\n'),
      level: 'warning',
    });
  });

  it.skipIf(process.platform === 'win32')('acknowledges a steer before the Felan tool result reaches Claude Code', async () => {
    vi.stubEnv('FAKE_CLAUDE_MODE', 'steer');
    const h = await fixture('host', true);
    await h.emit('session_start', { reason: 'new' });
    const provider = h.providers.get('claude-code')!;
    const systemPrompt = 'Felan fake CLI: captured system prompt.';
    bridgeTest.promptCaptures.record(systemPrompt, { custom: 'Fixture context.', contextFiles: [], skills: [] });
    const context = {
      systemPrompt,
      messages: [{ role: 'user' as const, content: 'use a Felan tool', timestamp: 0 }],
      tools: [{ name: 'lookup', description: 'Lookup', parameters: { type: 'object', properties: { query: { type: 'string' } } } }],
    };
    const run = (input: Parameters<Stream>[1]) => provider.streamSimple!(provider.models[0] as Parameters<Stream>[0], input, { sessionId: h.root }).result();
    const first = await run(context as unknown as Parameters<Stream>[1]);
    expect(first.stopReason, first.errorMessage).toBe('toolUse');
    expect(first.content).toEqual([{ type: 'toolCall', id: 'toolu_fixture', name: 'lookup', arguments: { query: 'example' } }]);
    const second = await run({ ...context, messages: [...context.messages, first, {
      role: 'toolResult', toolCallId: 'toolu_fixture', toolName: 'lookup', timestamp: 1, isError: false,
      content: [{ type: 'text', text: 'reply delivered by Felan' }],
    }, { role: 'user', content: 'continue with the steer', timestamp: 2 }] } as unknown as Parameters<Stream>[1]);
    expect(second.stopReason, second.errorMessage).toBe('stop');
    expect(second.content).toEqual([{ type: 'text', text: 'reply delivered by Felan; steer: continue with the steer' }]);
  });
});
