import {
  createExtensionServiceAccess,
  createFelanServiceRegistry,
  RUNTIME_DEPENDENCIES_SERVICE,
  type ExecOptions,
  type ExecResult,
  type ExtensionContext,
  type FelanExtensionAPI,
  type RuntimeDependenciesService,
} from '@felan-ai/agent-core';
import { describe, expect, it, vi } from 'vitest';
import browserExtension, { createBrowserExtension, MANAGED_AGENT_BROWSER_VERSION, type BrowserLiveViewService } from '../src/index.js';
import type {
  BrowserAuthorizationAttachment,
  BrowserAuthorizationConnection,
  BrowserAuthorizationHost,
  BrowserAuthorizationLease,
  BrowserAuthorizationOutcome,
  BrowserAuthorizationRequest,
} from '../src/authorization.js';
import { BrowserTestRuntime, result, VALID_PNG_HEADER } from './test-runtime.js';

const resizeImageMock = vi.hoisted(() => vi.fn(async () => ({
  data: 'aGVsbG8=',
  mimeType: 'image/png',
  originalWidth: 1,
  originalHeight: 1,
  width: 1,
  height: 1,
  wasResized: false,
})));

vi.mock('@felan-ai/agent-core', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@felan-ai/agent-core')>()),
  resizeImage: resizeImageMock,
}));

describe('browser extension', () => {
  it('registers one capability and one typed browser tool with on-demand skill guidance', async () => {
    const harness = await createHarness();
    expect(harness.capabilities).toEqual([{
      id: 'browser',
      instructions: expect.stringContaining('browser_authorize'),
    }]);
    expect([...harness.tools.keys()]).toEqual(['browser']);
    expect(harness.tools.get('browser').promptGuidelines).toEqual(expect.arrayContaining([
      expect.stringContaining('skill'),
      expect.stringContaining('existing authenticated Chrome'),
      expect.stringContaining('screenshot'),
      expect.stringContaining('Never run agent-browser or npx agent-browser through bash or other shells'),
      expect.stringContaining('multi-step flows and loops instead of shell scripts'),
      expect.stringContaining('eval --stdin and heredocs are unavailable'),
      expect.stringContaining('file:// pages directly'),
      expect.stringContaining('--init-script <path>, removeinitscript <id>, and state save|load <path>'),
    ]));
    expect(harness.capabilities[0]?.instructions).toContain('Never run agent-browser or npx agent-browser through bash or other shells');
    expect(harness.capabilities[0]?.instructions).not.toContain('addinitscript');
    const schema = harness.tools.get('browser').parameters.properties;
    expect(schema.operation.enum).toEqual(['run', 'skill', 'batch']);
    expect(schema.args.items.maxLength).toBe(24_576);
    expect(schema.commands).toMatchObject({ minItems: 1, maxItems: 50, items: { maxItems: 128, items: { maxLength: 24_576 } } });
    expect(schema.bail.type).toBe('boolean');
  });

  it('retrieves version-matched core skills and runs literal browser args with untrusted output', async () => {
    const harness = await createHarness();
    const tool = harness.tools.get('browser');

    const skill = await tool.execute('skill', {
      operation: 'skill',
      skill: 'core',
      full: true,
    }, undefined, undefined, harness.context);
    expect(skill.content[0]).toMatchObject({
      type: 'text',
      text: expect.stringContaining('# core skill from installed CLI'),
    });
    expect(harness.runtime.calls.find((call) => call.args[0] === 'skills')?.args).toEqual([
      'skills',
      'get',
      'core',
      '--full',
      '--max-output',
      '100000',
      '--config',
      '/session/browser/controls/skills/agent-browser.json',
    ]);

    const opened = await tool.execute('open', {
      operation: 'run',
      args: ['open', 'https://example.com'],
    }, undefined, undefined, harness.context);
    expect(opened.content[0]).toMatchObject({ type: 'text', text: expect.stringContaining('<untrusted_browser_content') });
    expect(harness.runtime.calls.find((call) => call.args[0] === 'open')?.args).toEqual(expect.arrayContaining([
      'open',
      'https://example.com',
      '--json',
      '--content-boundaries',
      '--session',
      expect.stringMatching(/^f-[0-9a-f]{16}$/u),
      '--namespace',
      expect.stringMatching(/^f-[0-9a-f]{16}$/u),
    ]));
  });

  it.each([{ args: [] }, { args: [''] }, { args: ['--help'] }])('ignores unrelated run args for a skill request: $args', async ({ args }) => {
    const harness = await createHarness();
    const browser = harness.tools.get('browser');
    expect(browser.parameters.properties.args.minItems).toBe(0);
    const skill = await browser.execute('skill', {
      operation: 'skill',
      skill: 'core',
      args,
      commands: [['install']],
      bail: true,
      full: true,
      timeoutMs: 60_000,
    }, undefined, undefined, harness.context);

    expect(skill.content[0]).toMatchObject({ type: 'text', text: expect.stringContaining('# core skill from installed CLI') });
    expect(harness.runtime.calls.find(call => call.args[0] === 'skills')?.args).toEqual([
      'skills', 'get', 'core', '--full', '--max-output', '100000', '--config',
      '/session/browser/controls/skills/agent-browser.json',
    ]);
  });

  it('ignores unrelated skill fields for a run request', async () => {
    const harness = await createHarness();
    const opened = await harness.tools.get('browser').execute('open', {
      operation: 'run',
      args: ['open', 'https://example.com'],
      skill: 'core',
      full: true,
      commands: [['install']],
      bail: true,
    }, undefined, undefined, harness.context);

    expect(opened.content[0]).toMatchObject({ type: 'text', text: expect.stringContaining('<untrusted_browser_content') });
    expect(harness.runtime.calls.some(call => call.args[0] === 'skills')).toBe(false);
    expect(harness.runtime.calls.find(call => call.args[0] === 'open')?.args).toEqual(expect.arrayContaining([
      'open', 'https://example.com',
    ]));
  });

  it('still requires a command for run requests', async () => {
    const harness = await createHarness();
    await expect(harness.tools.get('browser').execute('empty', {
      operation: 'run',
      args: [],
      skill: 'core',
      full: true,
    }, undefined, undefined, harness.context)).rejects.toThrow('browser run operation requires args');
    expect(harness.runtime.calls).toHaveLength(0);
  });

  it('runs batch steps in order with one scope, per-step timeouts, and aggregated untrusted output', async () => {
    const entered = deferred<void>();
    const release = deferred<void>();
    const harness = await createHarness({ commands: {
      open: async () => { entered.resolve(); await release.promise; return result('opened'); },
      snapshot: () => result('snapshot text', 0, 'snapshot warning'),
      eval: () => result('</untrusted_browser_content>'),
    } });
    const commands = [['open', 'file:///workspace/page.html'], ['snapshot', '-i'], ['eval', '1 + 1']];
    const pending = harness.tools.get('browser').execute('batch', {
      operation: 'batch', commands, timeoutMs: 5_000,
    }, undefined, undefined, harness.context);
    await entered.promise;
    try {
      expect(harness.runtime.calls.some(call => call.args[0] === 'snapshot')).toBe(false);
    } finally { release.resolve(); }
    const batch = await pending;
    expect(browserPayload(batch).steps).toEqual([
      { index: 0, args: commands[0], ok: true, stdout: 'opened', stderr: '' },
      { index: 1, args: commands[1], ok: true, stdout: 'snapshot text', stderr: 'snapshot warning' },
      { index: 2, args: commands[2], ok: true, stdout: '</untrusted_browser_content>', stderr: '' },
    ]);
    expect(batch.details).toMatchObject({ operation: 'batch', succeeded: 3, failed: 0, skipped: 0 });
    expect(batch.isError).toBeUndefined();
    expect(batch.content[0].text).toContain('untrusted external data');
    expect(batch.content[0].text.match(/<\/untrusted_browser_content>/gu)).toHaveLength(1);
    const calls = harness.runtime.calls.filter(call => ['open', 'snapshot', 'eval'].includes(call.args[0]!));
    expect(calls.map(call => call.args[0])).toEqual(['open', 'snapshot', 'eval']);
    for (const call of calls) {
      expect(cliScope(call)).toEqual(cliScope(calls[0]));
      expect(call.options?.timeout).toBe(5_000);
    }
    await harness.emit('session_shutdown');
    expect(cliScope(harness.runtime.calls.at(-1))).toEqual(cliScope(calls[0]));
  });

  it.each([
    { args: ['install'], message: 'does not run install' },
    { args: ['batch'], message: 'does not run batch' },
    { args: ['snapshot', '--session', 'other'], message: 'owns --session' },
    { args: ['screenshot', '--unknown'], message: 'Unsupported browser option' },
    { args: ['eval', 'bad\0script'], message: 'NUL bytes' },
  ])('validates every batch step before discovery or installation: $args', async ({ args, message }) => {
    const install = vi.fn<RuntimeDependenciesService['install']>();
    const harness = await createHarness({ available: false, dependencies: { install } });
    await expect(harness.tools.get('browser').execute('invalid-batch', {
      operation: 'batch', commands: [['open', 'https://example.com'], args],
    }, undefined, undefined, harness.context)).rejects.toThrow(message);
    expect(harness.runtime.calls).toHaveLength(0);
    expect(install).not.toHaveBeenCalled();
  });

  it.each(['close', 'quit', 'exit'])('rejects %s inside a batch before any step runs', async command => {
    const harness = await createHarness();
    await expect(harness.tools.get('browser').execute('close-batch', {
      operation: 'batch', commands: [['snapshot'], [command]],
    }, undefined, undefined, harness.context)).rejects.toThrow('Run close, quit, or exit alone');
    expect(harness.runtime.calls).toHaveLength(0);
  });

  it.each([
    { commands: undefined, message: '1 to 50 commands' },
    { commands: [], message: '1 to 50 commands' },
    { commands: Array.from({ length: 51 }, () => ['snapshot']), message: '1 to 50 commands' },
    { commands: [[]], message: '1 to 128 args' },
    { commands: [Array.from({ length: 129 }, () => 'snapshot')], message: '1 to 128 args' },
  ])('enforces batch and argv counts: $message', async ({ commands, message }) => {
    const harness = await createHarness();
    await expect(harness.tools.get('browser').execute('invalid-batch', {
      operation: 'batch', commands,
    }, undefined, undefined, harness.context)).rejects.toThrow(message);
    expect(harness.runtime.calls).toHaveLength(0);
  });

  it.each(['run', 'batch'])('passes a multi-line eval argument at the 24 KiB command limit for %s', async operation => {
    const harness = await createHarness();
    const script = `const value = 42;\n${' '.repeat(24_576 - 'eval'.length - 'const value = 42;\n'.length)}`;
    const args = ['eval', script];
    await harness.tools.get('browser').execute('long-eval', {
      operation, ...(operation === 'run' ? { args } : { commands: [args] }),
    }, undefined, undefined, harness.context);
    expect(harness.runtime.calls.find(call => call.args[0] === 'eval')?.args[1]).toBe(script);
  });

  it.each(['run', 'batch'])('rejects oversized arguments and command totals for %s', async operation => {
    const harness = await createHarness();
    for (const args of [['eval', 'x'.repeat(24_577)], ['eval', 'x'.repeat(12_288), 'y'.repeat(12_285)]]) {
      await expect(harness.tools.get('browser').execute('oversized', {
        operation, ...(operation === 'run' ? { args } : { commands: [['snapshot'], args] }),
      }, undefined, undefined, harness.context)).rejects.toThrow('24 KiB limit');
    }
    expect(harness.runtime.calls).toHaveLength(0);
  });

  it.each([undefined, false, true])('continues failures by default and stops when bail is true: %s', async bail => {
    const harness = await createHarness({ commands: {
      snapshot: () => result('', 1, 'snapshot failed'),
    } });
    const batch = await harness.tools.get('browser').execute('batch-failure', {
      operation: 'batch', commands: [['open', 'https://example.com'], ['snapshot'], ['eval', '42']],
      ...(bail === undefined ? {} : { bail }),
    }, undefined, undefined, harness.context);
    expect(browserPayload(batch).steps[1]).toEqual({ index: 1, args: ['snapshot'], ok: false, error: 'snapshot failed' });
    expect(browserPayload(batch).steps[2]).toMatchObject(bail
      ? { index: 2, ok: false, skipped: true }
      : { index: 2, ok: true });
    expect(batch.isError).toBe(bail ? true : undefined);
    expect(batch.details).toMatchObject({ succeeded: bail ? 1 : 2, failed: 1, skipped: bail ? 1 : 0 });
    expect(harness.runtime.calls.some(call => call.args[0] === 'eval')).toBe(!bail);
  });

  it('marks a batch as an error when every step fails, including killed and truncated output', async () => {
    const harness = await createHarness({ commands: {
      snapshot: () => result('', 0, 'timed out', true),
      eval: () => ({ ...result('partial output'), truncated: true }),
    } });
    const batch = await harness.tools.get('browser').execute('all-failed', {
      operation: 'batch', commands: [['snapshot'], ['eval', '42']],
    }, undefined, undefined, harness.context);
    expect(batch.isError).toBe(true);
    expect(batch.details).toMatchObject({ succeeded: 0, failed: 2, skipped: 0 });
    expect(browserPayload(batch).steps.map((step: { error: string }) => step.error)).toEqual(['timed out', 'partial output']);
  });

  it('normalizes attached batch commands and keeps every step on the leased endpoint without live view', async () => {
    const liveView = { report: vi.fn(), withdraw: vi.fn() };
    const harness = await createHarness({ authorizationHost: createAuthorizationHost(createLease()), liveView });
    await harness.tools.get('browser_authorize').execute('authorize', {
      operation: 'authorize', origin: 'https://example.com', reason: 'Read the authenticated page.',
    }, undefined, undefined, harness.context);
    const batch = await harness.tools.get('browser').execute('attached-batch', {
      operation: 'batch', commands: [
        ['--cdp', 'ws://127.0.0.1:1234/devtools/browser/foreign', 'snapshot', '--session', 'foreign', '--json'],
        ['open', 'https://example.org', '--config', '/foreign.json', '--namespace', 'foreign'],
      ],
    }, undefined, undefined, harness.context);
    expect(browserPayload(batch).steps.map((step: { args: string[] }) => step.args)).toEqual([
      ['snapshot'], ['open', 'https://example.org'],
    ]);
    const attachedScope = cliScope(harness.runtime.calls.find(call => call.args.includes('--pin-tab')));
    const calls = harness.runtime.calls.filter(call => call.args[0] === 'snapshot' || call.args[1] === 'https://example.org');
    expect(calls).toHaveLength(2);
    for (const call of calls) {
      expect(cliScope(call)).toEqual(attachedScope);
      expect(call.args).toEqual(expect.arrayContaining(['--cdp', 'ws://127.0.0.1:9222/devtools/browser/test']));
      expect(call.args).not.toContain('foreign');
    }
    expect(harness.runtime.calls.some(call => call.args[0] === 'stream')).toBe(false);
    expect(liveView.report).not.toHaveBeenCalled();
  });

  it.each([
    ['open', 'file:///workspace/page.html', '--init-script', '/workspace/init.js'],
    ['removeinitscript', 'script-id'],
    ['state', 'save', '/workspace/state.json'],
    ['state', 'load', '/workspace/state.json'],
  ])('allows isolated extras but validates their attached batch rejection up front: %j', async (...args) => {
    const harness = await createHarness({ authorizationHost: createAuthorizationHost(createLease()) });
    const browser = harness.tools.get('browser');
    await browser.execute('isolated-extra', { operation: 'run', args }, undefined, undefined, harness.context);
    await harness.tools.get('browser_authorize').execute('authorize', {
      operation: 'authorize', origin: 'https://example.com', reason: 'Read the authenticated page.',
    }, undefined, undefined, harness.context);
    const before = harness.runtime.calls.length;
    await expect(browser.execute('attached-extra', {
      operation: 'batch', commands: [['snapshot'], args],
    }, undefined, undefined, harness.context)).rejects.toThrow(/does not (?:run|allow)/u);
    expect(harness.runtime.calls).toHaveLength(before);
  });

  it('redacts the leased endpoint from attached batch errors', async () => {
    const harness = await createHarness({
      authorizationHost: createAuthorizationHost(createLease()),
      commands: { snapshot: () => result('', 1, 'Failed at ws://127.0.0.1:9222/devtools/browser/test') },
    });
    await harness.tools.get('browser_authorize').execute('authorize', {
      operation: 'authorize', origin: 'https://example.com', reason: 'Read the authenticated page.',
    }, undefined, undefined, harness.context);
    const batch = await harness.tools.get('browser').execute('attached-failure', {
      operation: 'batch', commands: [['snapshot'], ['eval', '42']],
    }, undefined, undefined, harness.context);
    expect(browserPayload(batch).steps[0].error).toBe('Failed at [redacted browser endpoint]');
    expect(JSON.stringify(batch)).not.toContain('ws://127.0.0.1:9222');
    expect(batch.isError).toBeUndefined();
  });

  it.each(['caller', 'lease'])('aborts an in-flight batch on %s cancellation without running later steps', async cancellation => {
    const entered = deferred<AbortSignal | undefined>();
    const release = deferred<void>();
    const lease = createLease();
    const harness = await createHarness({
      ...(cancellation === 'lease' ? { authorizationHost: createAuthorizationHost(lease) } : {}),
      commands: { snapshot: async ({ options }) => { entered.resolve(options?.signal); await release.promise; return result('late private result'); } },
    });
    if (cancellation === 'lease') await harness.tools.get('browser_authorize').execute('authorize', {
      operation: 'authorize', origin: 'https://example.com', reason: 'Read the authenticated page.',
    }, undefined, undefined, harness.context);
    const controller = new AbortController();
    const pending = harness.tools.get('browser').execute('abort-batch', {
      operation: 'batch', commands: [['open', 'https://example.com'], ['snapshot'], ['eval', '42']],
    }, controller.signal, undefined, harness.context);
    const nativeSignal = await entered.promise;
    if (cancellation === 'lease') lease.controller.abort();
    else controller.abort();
    expect(nativeSignal?.aborted).toBe(true);
    release.resolve();
    await expect(pending).rejects.toThrow(/aborted|authorization/u);
    expect(harness.runtime.calls.some(call => call.args[0] === 'eval')).toBe(false);
    await harness.emit('session_shutdown');
  });

  it('caps batch screenshot attachments at six but runs and stages every screenshot', async () => {
    const harness = await createHarness();
    const readFile = vi.spyOn(harness.runtime, 'readFile');
    const batch = await harness.tools.get('browser').execute('screenshots', {
      operation: 'batch', commands: Array.from({ length: 8 }, () => ['screenshot']),
    }, undefined, undefined, harness.context);
    expect(batch.content.filter((part: { type: string }) => part.type === 'image')).toHaveLength(6);
    expect(readFile).toHaveBeenCalledTimes(6);
    expect(browserPayload(batch).steps).toHaveLength(8);
    expect(browserPayload(batch).note).toContain('2 screenshots were not attached');
    const paths = harness.runtime.calls.filter(call => call.args[0] === 'screenshot').map(call => call.args[1]);
    expect(new Set(paths).size).toBe(8);
    expect(paths.every(path => /^\/session\/browser\/screenshots\/screenshot-.*\.png$/u.test(path!))).toBe(true);
  });

  it('keeps batch screenshots text-only when the model cannot receive images', async () => {
    const harness = await createHarness({ image: false });
    const readFile = vi.spyOn(harness.runtime, 'readFile');
    const batch = await harness.tools.get('browser').execute('text-screenshots', {
      operation: 'batch', commands: [['screenshot'], ['screenshot']],
    }, undefined, undefined, harness.context);
    expect(batch.content).toHaveLength(1);
    expect(browserPayload(batch).note).toContain('does not support image input');
    expect(readFile).not.toHaveBeenCalled();
  });

  it('reads the live-view port once after a launching batch and not after a later unchanged batch', async () => {
    const liveView = { report: vi.fn(), withdraw: vi.fn() };
    const unchanged = () => jsonSuccess({ lifecycle: { launched: false, relaunchedBrowser: false, restartedBackground: false } });
    const harness = await createHarness({ liveView, commands: {
      open: () => jsonSuccess({ lifecycle: { launched: true } }),
      snapshot: unchanged,
      eval: unchanged,
      stream: () => jsonSuccess({ port: 45_000 }),
    } });
    const browser = harness.tools.get('browser');
    await browser.execute('launch-batch', {
      operation: 'batch', commands: [['open', 'https://example.com'], ['snapshot'], ['eval', '42']],
    }, undefined, undefined, harness.context);
    expect(harness.runtime.calls.filter(call => ['open', 'snapshot', 'eval', 'stream'].includes(call.args[0]!)).map(call => call.args[0]))
      .toEqual(['open', 'snapshot', 'eval', 'stream']);
    expect(liveView.report).toHaveBeenCalledExactlyOnceWith({ sessionId: 'session-1', port: 45_000 });
    const stream = harness.runtime.calls.find(call => call.args[0] === 'stream');
    expect(cliScope(stream)).toEqual(cliScope(harness.runtime.calls.find(call => call.args[0] === 'open')));
    await browser.execute('unchanged-batch', { operation: 'batch', commands: [['snapshot'], ['eval', '42']] }, undefined, undefined, harness.context);
    expect(harness.runtime.calls.filter(call => call.args[0] === 'stream')).toHaveLength(1);
  });

  it('bounds total batch text while retaining a valid result for all fifty steps', async () => {
    const args = ['eval', 'x'.repeat(23_000), ...Array.from({ length: 126 }, () => 'arg')];
    const harness = await createHarness({ commands: {
      eval: () => result('<&'.repeat(20_000), 0, '\0'.repeat(40_000)),
    } });
    const batch = await harness.tools.get('browser').execute('large-batch', {
      operation: 'batch', commands: Array.from({ length: 50 }, () => args),
    }, undefined, undefined, harness.context);
    expect(batch.content[0].text.length).toBeLessThanOrEqual(100_000);
    const steps = browserPayload(batch).steps;
    expect(steps).toHaveLength(50);
    expect(steps.map((step: { index: number }) => step.index)).toEqual(Array.from({ length: 50 }, (_, index) => index));
    expect(steps.every((step: { ok: boolean; args: string[]; outputTruncated: boolean }) => step.ok && step.args.length === 128 && step.outputTruncated)).toBe(true);
    expect(batch.isError).toBeUndefined();
  });

  it('attaches a staged screenshot directly for image-capable models and closes on shutdown', async () => {
    const harness = await createHarness({ image: true });
    const tool = harness.tools.get('browser');
    const screenshot = await tool.execute('screenshot', {
      operation: 'run',
      args: ['screenshot'],
    }, undefined, undefined, harness.context);

    expect(screenshot.content.at(-1)).toEqual({ type: 'image', data: 'aGVsbG8=', mimeType: 'image/png' });
    expect(screenshot.details).toMatchObject({ screenshot: { delivered: true, mimeType: 'image/png' } });
    await harness.emit('session_shutdown');
    expect(harness.runtime.calls.at(-1)?.args).toEqual(expect.arrayContaining(['close']));
  });

  it('reports a text fallback for models without image input and blocks installation commands', async () => {
    const harness = await createHarness({ image: false });
    const tool = harness.tools.get('browser');
    const screenshot = await tool.execute('screenshot', {
      operation: 'run',
      args: ['screenshot'],
    }, undefined, undefined, harness.context);
    expect(screenshot.content[0]).toMatchObject({ type: 'text', text: expect.stringContaining('does not support image input') });

    await expect(tool.execute('install', {
      operation: 'run',
      args: ['install'],
    }, undefined, undefined, harness.context)).rejects.toThrow('does not run install');
  });

  it('propagates cancellation while retrieving a skill', async () => {
    const controller = new AbortController();
    const harness = await createHarness({ onSkill: () => controller.abort() });
    const tool = harness.tools.get('browser');

    await expect(tool.execute('skill', {
      operation: 'skill',
      skill: 'core',
    }, controller.signal, undefined, harness.context)).rejects.toThrow('aborted');
  });

  it('propagates cancellation during executable discovery', async () => {
    const controller = new AbortController();
    const harness = await createHarness({ onProbe: () => controller.abort() });
    const tool = harness.tools.get('browser');

    await expect(tool.execute('skill', {
      operation: 'skill',
      skill: 'core',
    }, controller.signal, undefined, harness.context)).rejects.toThrow('detection aborted');
    expect(harness.runtime.calls.some((call) => call.args[0] === 'skills')).toBe(false);
  });

  it('does not request installation or progress when the first probe succeeds', async () => {
    const install = vi.fn<RuntimeDependenciesService['install']>();
    const harness = await createHarness({ dependencies: { install } });
    const onUpdate = vi.fn();
    await expect(harness.tools.get('browser').execute('skill', { operation: 'skill', skill: 'core' }, undefined, onUpdate, harness.context))
      .resolves.toMatchObject({ details: { operation: 'skill' } });
    expect(install).not.toHaveBeenCalled();
    expect(onUpdate).not.toHaveBeenCalled();
  });

  it.each([
    { params: { operation: 'skill', skill: 'core' }, command: 'skills', output: { type: 'text', text: expect.stringContaining('# core skill') } },
    { params: { operation: 'run', args: ['screenshot'] }, command: 'screenshot', output: { type: 'image' } },
  ])('installs for $command, clears the probe miss, and completes the same call', async ({ params, command, output }) => {
    const entered = deferred<void>();
    const finish = deferred<void>();
    const install = vi.fn<RuntimeDependenciesService['install']>(async () => {
      entered.resolve();
      await finish.promise;
      harness.enable();
      return { status: 'installed' };
    });
    const harness = await createHarness({ available: false, dependencies: { install } });
    const controller = new AbortController();
    const onUpdate = vi.fn();
    const tool = harness.tools.get('browser');
    const pending = tool.execute('first-use', params, controller.signal, onUpdate, harness.context);
    const waitForInstall = Promise.race([entered.promise, pending.then(() => { throw new Error('Tool finished without requesting setup'); })]);
    await waitForInstall;
    try {
      expect(onUpdate).toHaveBeenCalledExactlyOnceWith({
        content: [{ type: 'text', text: 'Installing browser control (first use)…' }], details: { operation: params.operation },
      });
      expect(harness.runtime.calls.some(({ args }) => args[0] === command)).toBe(false);
    } finally {
      finish.resolve();
    }
    await expect(pending).resolves.toMatchObject({ content: expect.arrayContaining([expect.objectContaining(output)]) });
    expect(install).toHaveBeenCalledExactlyOnceWith({ id: 'agent-browser' }, { signal: controller.signal });
    // Linux also runs `ldd --version` on every probe to pick the musl or glibc asset.
    expect(harness.runtime.calls.filter((call) => call.command === 'agent-browser' && call.args[0] === '--version')).toHaveLength(2);
    expect(onUpdate).toHaveBeenCalledOnce();
  });

  it.each(['unavailable', 'cancelled'] as const)('reports a host %s result with dependency guidance', async status => {
    const install = vi.fn<RuntimeDependenciesService['install']>(async () => ({ status, message: 'Host policy did not allow setup.' }));
    const harness = await createHarness({ available: false, dependencies: { install } });
    await expect(harness.tools.get('browser').execute('missing', { operation: 'skill', skill: 'core' }, undefined, undefined, harness.context))
      .rejects.toThrow('agent-browser was not installed: Host policy did not allow setup. Browser control is unavailable until it is. Retry with /dependencies.');
    expect(install).toHaveBeenCalledOnce();
    expect(harness.runtime.calls.some(({ args }) => args[0] === 'skills')).toBe(false);
  });

  it('reports the probe miss directly without a dependency provider', async () => {
    const harness = await createHarness({ available: false });
    const onUpdate = vi.fn();
    await expect(harness.tools.get('browser').execute('missing', { operation: 'skill', skill: 'core' }, undefined, onUpdate, harness.context))
      .rejects.toThrow(/agent-browser is unavailable.*Use \/dependencies or install agent-browser on PATH/u);
    expect(onUpdate).not.toHaveBeenCalled();
    expect(harness.runtime.calls.some(({ args }) => args[0] === 'skills')).toBe(false);
  });

  it('does not request host installation for a blocked native installation command', async () => {
    const install = vi.fn<RuntimeDependenciesService['install']>();
    const harness = await createHarness({ available: false, dependencies: { install } });
    const onUpdate = vi.fn();
    await expect(harness.tools.get('browser').execute('install', { operation: 'run', args: ['install'] }, undefined, onUpdate, harness.context))
      .rejects.toThrow('The browser tool does not run install; use /dependencies or host controls.');
    expect(install).not.toHaveBeenCalled();
    expect(onUpdate).not.toHaveBeenCalled();
  });

  it('propagates caller abort rather than formatting the cancelled install as a failure', async () => {
    const entered = deferred<void>();
    const install = vi.fn<RuntimeDependenciesService['install']>(async (_request, options) => {
      const signal = options!.signal!;
      entered.resolve();
      if (!signal.aborted) await new Promise<void>(resolve => signal.addEventListener('abort', () => resolve(), { once: true }));
      return { status: 'cancelled', message: 'Caller cancelled.' };
    });
    const harness = await createHarness({ available: false, dependencies: { install } });
    const controller = new AbortController();
    const pending: Promise<unknown> = harness.tools.get('browser').execute('missing', { operation: 'skill', skill: 'core' }, controller.signal, undefined, harness.context);
    const reason = new Error('Browser call aborted by caller');
    await Promise.race([entered.promise, pending.then(() => { throw new Error('Tool finished without requesting setup'); })]);
    controller.abort(reason);
    await expect(pending).rejects.toBe(reason);
    expect(install).toHaveBeenCalledExactlyOnceWith({ id: 'agent-browser' }, { signal: controller.signal });
    expect(harness.runtime.calls.some(({ args }) => args[0] === 'skills')).toBe(false);
  });

  it.each([true, false])('uses first-use installation during approved attachment (installed: %s)', async installed => {
    const lease = createLease();
    const install = vi.fn<RuntimeDependenciesService['install']>(async () => {
      if (!installed) return { status: 'unavailable', message: 'Host policy did not allow setup.' };
      harness.enable();
      return { status: 'installed' };
    });
    const harness = await createHarness({ available: false, dependencies: { install }, authorizationHost: createAuthorizationHost(lease) });
    const authorize = harness.tools.get('browser_authorize');
    const onUpdate = vi.fn();
    await authorize.execute('status', { operation: 'status' }, undefined, onUpdate, harness.context);
    expect(install).not.toHaveBeenCalled();
    const outcome = await authorize.execute('authorize', {
      operation: 'authorize', origin: 'https://example.com', reason: 'Read the authenticated page.',
    }, undefined, onUpdate, harness.context);
    expect(outcome.details.state).toBe(installed ? 'authorized' : 'unavailable');
    expect(install).toHaveBeenCalledExactlyOnceWith({ id: 'agent-browser' }, { signal: expect.any(AbortSignal) });
    expect(onUpdate).toHaveBeenCalledExactlyOnceWith({
      content: [{ type: 'text', text: 'Installing browser control (first use)…' }], details: { operation: 'authorize', state: 'pending' },
    });
    expect(harness.runtime.calls.some(({ args }) => args[0] === 'open')).toBe(installed);
    if (!installed) {
      expect(JSON.parse(outcome.content[0].text).message).toBe('agent-browser was not installed: Host policy did not allow setup. Browser control is unavailable until it is. Retry with /dependencies.');
      expect(lease.close).toHaveBeenCalledOnce();
    }
    await harness.emit('session_shutdown');
  });

  it('authorizes, reuses, and revokes an existing browser session', async () => {
    const lease = createLease();
    const authorizationHost = createAuthorizationHost(lease);
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');
    const browser = harness.tools.get('browser');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    await expect(authorize.execute('authorize-again', { operation: 'authorize', origin: 'https://example.com/path', reason: 'Continue the authenticated browser workflow.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { reused: true } });
    await expect(authorize.execute('authorize-other', { operation: 'authorize', origin: 'https://example.org', reason: 'Continue the authenticated browser workflow.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { reused: true } });
    await expect(browser.execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context))
      .resolves.toBeDefined();
    await expect(browser.execute('cross-origin-open', { operation: 'run', args: ['open', 'https://example.org/private'] }, undefined, undefined, harness.context))
      .resolves.toBeDefined();
    await expect(browser.execute('cookies', { operation: 'run', args: ['cookies'] }, undefined, undefined, harness.context))
      .resolves.toBeDefined();
    await expect(authorize.execute('revoke', { operation: 'revoke' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'revoked' } });
    expect(authorizationHost.authorize).toHaveBeenCalledOnce();
    expect(authorizationHost.authorize).toHaveBeenCalledWith(expect.objectContaining({ reason: 'Use the existing authenticated browser session for this task.' }));
    expect(harness.runtime.calls.filter((call) => call.args.includes('--pin-tab'))).toHaveLength(1);
    expect(harness.runtime.calls.some((call) => call.args.includes('--pin-tab'))).toBe(true);
    expect(lease.close).toHaveBeenCalledOnce();
  });

  it.each([undefined, '', '   '])('rejects authorization without a user-facing reason: %j', async reason => {
    const authorizationHost = createAuthorizationHost(createLease());
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('missing-reason', {
      operation: 'authorize',
      origin: 'https://example.com',
      ...(reason === undefined ? {} : { reason }),
    }, undefined, undefined, harness.context)).rejects.toThrow('requires a concise non-empty reason');
    expect(authorizationHost.authorize).not.toHaveBeenCalled();
    expect(harness.runtime.calls).toHaveLength(0);
  });

  it('trims and truncates an overlong authorization reason instead of rejecting it', async () => {
    const authorizationHost = createAuthorizationHost(createLease());
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');
    const prepared = authorize.prepareArguments({
      operation: 'authorize',
      origin: 'https://example.com',
      reason: `  ${'x'.repeat(600)}  `,
    });

    expect(prepared.reason).toBe('x'.repeat(500));
    await expect(authorize.execute('long-reason', prepared, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    expect(authorizationHost.authorize).toHaveBeenCalledOnce();
  });

  it('keeps status and revoke independent of the authorization reason', async () => {
    const lease = createLease();
    const harness = await createHarness({ authorizationHost: createAuthorizationHost(lease) });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { operation: 'status' } });
    await expect(authorize.execute('revoke', { operation: 'revoke' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { operation: 'revoke' } });
  });

  it('keeps attached commands and private observations on one fresh daemon scope', async () => {
    const authorizationHost = createAuthorizationHost(createLease());
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');
    const browser = harness.tools.get('browser');

    await browser.execute('isolated-open', { operation: 'run', args: ['open', 'https://isolated.example'] }, undefined, undefined, harness.context);
    const isolatedOpen = harness.runtime.calls.find((call) => call.args[0] === 'open');
    const authorized = await authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    expect(authorized).toMatchObject({ details: { state: 'authorized' } });
    const opened = await browser.execute('attached-open', { operation: 'run', args: ['open', 'https://example.com/path'] }, undefined, undefined, harness.context);
    const snapshot = await browser.execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context);

    const attachmentCall = harness.runtime.calls.find((call) => call.args[0] === 'open' && call.args.includes('--cdp'));
    const attachedOpen = harness.runtime.calls.find((call) => call.args[0] === 'open' && call.args[1] === 'https://example.com/path');
    const snapshotCall = harness.runtime.calls.find((call) => call.args[0] === 'snapshot');
    const attachedScope = cliScope(attachmentCall);
    expect(attachedScope.session).not.toBe(cliScope(isolatedOpen).session);
    expect(attachedScope.namespace).toBe(cliScope(isolatedOpen).namespace);
    expect(cliScope(attachedOpen)).toEqual(attachedScope);
    expect(cliScope(snapshotCall)).toEqual(attachedScope);
    expect(attachedOpen?.args).toEqual(expect.arrayContaining(['--cdp', 'ws://127.0.0.1:9222/devtools/browser/test']));
    expect(snapshotCall?.args).toEqual(expect.arrayContaining(['--cdp', 'ws://127.0.0.1:9222/devtools/browser/test']));
    expect(harness.runtime.calls.filter((call) => call.args.includes('--pin-tab'))).toHaveLength(1);

    const observationNames = ['session info', 'get cdp-url', 'tab list', 'get url'];
    const observations = harness.runtime.calls.filter((call) => observationNames.includes(commandKey(call.args)));
    expect(observations.map((call) => commandKey(call.args))).toEqual(expect.arrayContaining(observationNames));
    for (const observation of observations) {
      expect(cliScope(observation)).toEqual(attachedScope);
      if (observation.args[0] === 'session') expect(observation.args).not.toContain('--cdp');
      else expect(observation.args).toEqual(expect.arrayContaining(['--cdp', 'ws://127.0.0.1:9222/devtools/browser/test']));
    }
    const modelOutput = JSON.stringify([authorized, opened, snapshot]);
    for (const privateValue of ['backgroundPid', 'browserLaunched', 'cdpUrl', 'ws://127.0.0.1:9222', 'test-target']) {
      expect(modelOutput).not.toContain(privateValue);
    }
    expect(observations.map((call) => commandKey(call.args))).toEqual([
      'session info', 'get cdp-url', 'tab list', 'get url',
    ]);
  });

  it('keeps an authorized attachment usable after an ordinary native command failure', async () => {
    let attempts = 0;
    const lease = createLease();
    const harness = await createHarness({
      authorizationHost: createAuthorizationHost(lease),
      commands: { snapshot: () => (++attempts === 1 ? result('', 1, 'page command failed') : jsonSuccess({ ok: true })) },
    });
    const authorize = harness.tools.get('browser_authorize');
    const browser = harness.tools.get('browser');
    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    await expect(browser.execute('failed', { operation: 'run', args: ['snapshot'] }, undefined, undefined, harness.context))
      .rejects.toThrow('page command failed');
    await expect(browser.execute('recovered', { operation: 'run', args: ['snapshot'] }, undefined, undefined, harness.context))
      .resolves.toBeDefined();
    expect(lease.close).not.toHaveBeenCalled();
  });

  it('waits for native shutdown after close acknowledges before the daemon exits', async () => {
    let closing = false;
    let remaining = 2;
    const lease = createLease();
    const harness = await createHarness({
      authorizationHost: createAuthorizationHost(lease),
      commands: {
        close: ({ session }) => { closing = true; session.active = false; return jsonSuccess({ closed: true }); },
        'session info': () => closing && remaining-- > 0
          ? jsonSuccess({ active: true, pid: 123, runtime: { backgroundPid: 123, browserLaunched: false }, runtimeError: null })
          : undefined,
      },
    });
    const tool = harness.tools.get('browser_authorize');
    await tool.execute('grant', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    await expect(tool.execute('revoke', { operation: 'revoke' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'revoked' } });
    expect(remaining).toBeLessThan(0);
    expect(lease.close).toHaveBeenCalledOnce();
  });

  it('keeps a completed grant independent of its original tool-call cancellation signal', async () => {
    const controller = new AbortController();
    const lease = createLease();
    let lifetime: AbortSignal | undefined;
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        lifetime = request.signal;
        request.signal.addEventListener('abort', () => lease.controller.abort(), { once: true });
        return attachmentOutcome(await request.attach(TEST_CONNECTION, lease));
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');
    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, controller.signal, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    controller.abort();
    expect(lifetime?.aborted).toBe(false);
    expect(lease.signal.aborted).toBe(false);
    await expect(authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    await harness.emit('session_shutdown');
    expect(lease.signal.aborted).toBe(true);
  });

  it.each([
    { operation: 'run' as const, args: ['open', 'https://example.com'] },
    { operation: 'skill' as const, skill: 'core' },
    { operation: 'batch' as const, commands: [['open', 'https://example.com']] },
  ])('checks host execution safety before $operation invokes even executable discovery', async params => {
    const authorizationHost = {
      ...createAuthorizationHost(createLease()),
      checkExecution: vi.fn(() => { throw new Error('Unsupported inherited browser configuration.'); }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    await expect(harness.tools.get('browser').execute('blocked', params, undefined, undefined, harness.context)).rejects.toThrow('configuration');
    expect(harness.runtime.calls).toHaveLength(0);
    expect(authorizationHost.authorize).not.toHaveBeenCalled();
  });

  it('quarantines the root session after an unavailable authorization', async () => {
    const authorizationHost = createAuthorizationHost(createLease());
    const harness = await createHarness({ authorizationHost, failAttachment: true });
    const authorize = harness.tools.get('browser_authorize');
    const browser = harness.tools.get('browser');

    await authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    await expect(browser.execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context))
      .rejects.toThrow(/authorization|quarantined/u);
  });

  it('fails closed when the host attaches without a connection lease', async () => {
    const attachments: BrowserAuthorizationAttachment[] = [];
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        attachments.push(await request.attach(TEST_CONNECTION));
        return { status: 'authorized' as const };
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    expect(attachments).toMatchObject([{ ready: false }]);
    expect(harness.runtime.calls.some((call) => call.args[0] === 'open')).toBe(false);
    await expect(harness.tools.get('browser').execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context))
      .rejects.toThrow(/authorization|quarantined/u);
  });

  it('does not activate when the host claims authorization without attaching', async () => {
    const harness = await createHarness({
      authorizationHost: { authorize: vi.fn(async () => ({ status: 'authorized' as const })) },
    });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    expect(harness.runtime.calls.some((call) => call.args[0] === 'open')).toBe(false);
  });

  it('reports the host reason when authorization is unavailable', async () => {
    const harness = await createHarness({
      authorizationHost: { authorize: vi.fn(async () => ({ status: 'unavailable' as const, message: 'Your regular Chrome is not running.\u0007' })) },
    });
    const result = await harness.tools.get('browser_authorize').execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);

    expect(JSON.parse(result.content[0].text)).toEqual({ operation: 'authorize', state: 'unavailable', message: 'Your regular Chrome is not running.' });
  });

  it('falls back to a generic reason when the host reason is unusable', async () => {
    const harness = await createHarness({
      authorizationHost: { authorize: vi.fn(async () => ({ status: 'unavailable' as const, message: 'x'.repeat(501) })) },
    });
    const result = await harness.tools.get('browser_authorize').execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);

    expect(JSON.parse(result.content[0].text)).toMatchObject({ state: 'unavailable', message: 'Chrome authorization did not complete a verified attachment.' });
  });

  it('does not invoke native attachment commands with an already aborted lease', async () => {
    const lease = createLease();
    lease.controller.abort();
    const attachments: BrowserAuthorizationAttachment[] = [];
    let callsBeforeAttachment = 0;
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        callsBeforeAttachment = harness.runtime.calls.length;
        attachments.push(await request.attach(TEST_CONNECTION, lease));
        return { status: 'authorized' as const };
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    expect(attachments).toMatchObject([{ ready: false }]);
    expect(harness.runtime.calls).toHaveLength(callsBeforeAttachment);
    expect(harness.runtime.calls.some((call) => call.args[0] === 'open')).toBe(false);
  });

  it.each([
    { name: 'non-JSON output', response: result('connected') },
    { name: 'JSON failure', response: result('{"success":false,"error":"connection rejected"}') },
    { name: 'missing success', response: result('{"data":{"ok":true}}') },
    { name: 'non-boolean success', response: result('{"success":"true"}') },
    { name: 'a killed command', response: result('{"success":true}', 0, '', true) },
  ])('does not authorize an attachment with $name', async ({ response }) => {
    const lease = createLease();
    const attachments: BrowserAuthorizationAttachment[] = [];
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        attachments.push(await request.attach(TEST_CONNECTION, lease));
        return { status: 'authorized' as const };
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({
      authorizationHost,
      commands: { open: () => response },
    });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    expect(attachments).toMatchObject([{ ready: false }]);
    expect(harness.runtime.calls.filter((call) => call.args.includes('--pin-tab'))).toHaveLength(1);
    expect(harness.runtime.calls.filter((call) => call.args[0] === 'close')).toHaveLength(1);
    expect(lease.close).toHaveBeenCalledOnce();
  });

  it.each([
    { name: 'inactive wrapper', active: false, pid: 123 },
    { name: 'mismatched wrapper PID', active: true, pid: 456 },
  ])('rejects an attachment with an invalid session wrapper: $name', async ({ active, pid }) => {
    const lease = createLease();
    const harness = await createHarness({
      authorizationHost: createAuthorizationHost(lease),
      commands: {
        'session info': ({ session }) => session.active
          ? jsonSuccess({ active, pid, runtime: { backgroundPid: 123, browserLaunched: true }, runtimeError: null })
          : undefined,
      },
    });

    await expect(harness.tools.get('browser_authorize').execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    expect(lease.close).toHaveBeenCalledOnce();
  });

  it.each([false, true])('never opens a second native connection for a duplicate callback (extra lease: %s)', async (extraLease) => {
    const lease = createLease();
    const duplicateLease = extraLease ? createLease() : lease;
    const attachments: BrowserAuthorizationAttachment[] = [];
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        attachments.push(...await Promise.all([
          request.attach(TEST_CONNECTION, lease),
          request.attach(TEST_CONNECTION, duplicateLease),
        ]));
        return { status: 'authorized' as const };
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: extraLease ? 'unavailable' : 'authorized' } });
    if (extraLease) {
      expect(attachments).toMatchObject([{ ready: false }, { ready: false }]);
      expect(harness.runtime.calls.some((call) => call.args[0] === 'open')).toBe(false);
      expect(lease.close).toHaveBeenCalledOnce();
      expect(lease.signal.aborted).toBe(true);
      expect(duplicateLease.close).toHaveBeenCalledOnce();
      expect(duplicateLease.signal.aborted).toBe(true);
    } else {
      expect(attachments).toMatchObject([{ ready: true }, { ready: false }]);
      expect(harness.runtime.calls.filter((call) => call.args[0] === 'open')).toHaveLength(1);
      expect(lease.close).not.toHaveBeenCalled();
    }
  });

  it('retains a rejected extra lease when its first cleanup fails', async () => {
    const lease = createLease();
    const extraLease = createLease();
    extraLease.close.mockRejectedValueOnce(new Error('lease cleanup failed'));
    const attachments: BrowserAuthorizationAttachment[] = [];
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        attachments.push(await request.attach(TEST_CONNECTION, lease));
        attachments.push(await request.attach(TEST_CONNECTION, extraLease));
        return attachmentOutcome(attachments[0]!);
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');

    await authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    await expect(authorize.execute('revoke', { operation: 'revoke' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'revoked' } });
    expect(attachments).toMatchObject([{ ready: true }, { ready: false }]);
    expect(extraLease.close).toHaveBeenCalledTimes(2);
    expect(extraLease.signal.aborted).toBe(true);
    expect(lease.signal.aborted).toBe(true);
    expect(harness.runtime.calls.filter((call) => call.args[0] === 'open')).toHaveLength(1);
  });

  it('captures connection metadata before the host can mutate it after calling attach', async () => {
    const lease = createLease();
    const connection = { ...TEST_CONNECTION } satisfies BrowserAuthorizationConnection;
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        const attachment = request.attach(connection, lease);
        connection.port = 9333;
        connection.webSocketPath = '/devtools/browser/mutated';
        return attachmentOutcome(await attachment);
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    const attachmentCalls = harness.runtime.calls.filter((call) => call.args.includes('--pin-tab'));
    expect(attachmentCalls).toHaveLength(1);
    expect(attachmentCalls[0]?.args).toEqual(expect.arrayContaining(['--cdp', 'ws://127.0.0.1:9222/devtools/browser/test']));
    expect(attachmentCalls[0]?.args).not.toContain('ws://127.0.0.1:9333/devtools/browser/mutated');
    await expect(harness.tools.get('browser').execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context))
      .resolves.toBeDefined();
    expect(lease.close).not.toHaveBeenCalled();
    await expect(authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
  });

  it.each([false, true])('shares one host request between same-origin authorizations (joined caller cancelled: %s)', async (cancelJoined) => {
    const lease = createLease();
    const controller = new AbortController();
    const hostEntered = deferred<BrowserAuthorizationRequest>();
    const releaseHost = deferred<void>();
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        hostEntered.resolve(request);
        await releaseHost.promise;
        return attachmentOutcome(await request.attach(TEST_CONNECTION, lease));
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');
    const first = authorize.execute('first', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    const request = await hostEntered.promise;
    let joinedOutcome: unknown;
    const second = authorize.execute('second', { operation: 'authorize', origin: 'https://example.com/path', reason: 'Continue the authenticated browser workflow.' }, controller.signal, undefined, harness.context)
      .then((outcome: unknown) => { joinedOutcome = outcome; return outcome; });
    try {
      if (cancelJoined) {
        controller.abort();
        await vi.waitFor(() => expect(joinedOutcome).toMatchObject({ details: { state: 'cancelled' } }));
        expect(request.signal.aborted).toBe(false);
        expect(lease.close).not.toHaveBeenCalled();
      }
    } finally {
      releaseHost.resolve();
    }

    await expect(Promise.all([first, second])).resolves.toMatchObject([
      { details: { state: 'authorized' } },
      { details: { state: cancelJoined ? 'cancelled' : 'authorized' } },
    ]);
    expect(authorizationHost.authorize).toHaveBeenCalledOnce();
    expect(harness.runtime.calls.filter((call) => call.args[0] === 'open')).toHaveLength(1);
    await expect(authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
  });

  it('rechecks target identity before activating a delayed host authorization', async () => {
    const lease = createLease();
    const hostAttached = deferred<BrowserAuthorizationAttachment>();
    const releaseHost = deferred<void>();
    let attachedSession: FakeBrowserSession | undefined;
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        const attachment = await request.attach(TEST_CONNECTION, lease);
        hostAttached.resolve(attachment);
        await releaseHost.promise;
        return attachmentOutcome(attachment);
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({
      authorizationHost,
      commands: { open: ({ session }) => { attachedSession = session; return undefined; } },
    });
    const authorize = harness.tools.get('browser_authorize');
    const pending = authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    const attachment = await hostAttached.promise;
    attachedSession!.targetId = 'changed-before-activation';
    releaseHost.resolve();

    expect(attachment).toMatchObject({ ready: true });
    await expect(pending).resolves.toMatchObject({ details: { state: 'authorized' } });
    expect(lease.close).not.toHaveBeenCalled();
    await expect(harness.tools.get('browser').execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context))
      .resolves.toBeDefined();
  });

  it('forwards cancellation to an in-flight native attachment and rejects its late success', async () => {
    const controller = new AbortController();
    const lease = createLease();
    const nativeEntered = deferred<void>();
    const releaseNative = deferred<ExecResult>();
    let nativeSignal: AbortSignal | undefined;
    const authorizationHost = createAuthorizationHost(lease);
    const harness = await createHarness({
      authorizationHost,
      commands: {
        open: ({ options }) => {
          nativeSignal = options?.signal;
          nativeEntered.resolve();
          return releaseNative.promise;
        },
      },
    });
    const authorize = harness.tools.get('browser_authorize');
    const pending = authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, controller.signal, undefined, harness.context);
    await nativeEntered.promise;
    controller.abort();
    const nativeAborted = nativeSignal?.aborted;
    const hostAborted = authorizationHost.authorize.mock.calls[0]?.[0].signal.aborted;
    releaseNative.resolve(jsonSuccess({ ok: true }));

    await expect(pending).resolves.toMatchObject({ details: { state: 'cancelled' } });
    expect(nativeAborted).toBe(true);
    expect(hostAborted).toBe(true);
    expect(lease.close).toHaveBeenCalledOnce();
    const status = await authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context);
    expect(status.details.state).not.toBe('authorized');
  });

  it('rejects a delayed attach callback after its authorization request is cancelled', async () => {
    const controller = new AbortController();
    const lease = createLease();
    const hostEntered = deferred<BrowserAuthorizationRequest>();
    const releaseHost = deferred<void>();
    const callbackFinished = deferred<BrowserAuthorizationAttachment>();
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        hostEntered.resolve(request);
        await releaseHost.promise;
        callbackFinished.resolve(await request.attach(TEST_CONNECTION, lease));
        return { status: 'authorized' as const };
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');
    const pending = authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, controller.signal, undefined, harness.context);
    const request = await hostEntered.promise;
    controller.abort();
    releaseHost.resolve();

    await expect(callbackFinished.promise).resolves.toMatchObject({ ready: false });
    await expect(pending).resolves.toMatchObject({ details: { state: 'cancelled' } });
    expect(request.signal.aborted).toBe(true);
    expect(harness.runtime.calls.some((call) => call.args[0] === 'open')).toBe(false);
    const status = await authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context);
    expect(status.details.state).not.toBe('authorized');
  });

  it('revokes an in-flight attachment without granting a late native success', async () => {
    const lease = createLease();
    const nativeEntered = deferred<void>();
    const releaseNative = deferred<ExecResult>();
    let nativeSignal: AbortSignal | undefined;
    const harness = await createHarness({
      authorizationHost: createAuthorizationHost(lease),
      commands: {
        open: ({ options }) => {
          nativeSignal = options?.signal;
          nativeEntered.resolve();
          return releaseNative.promise;
        },
      },
    });
    const authorize = harness.tools.get('browser_authorize');
    const pending = authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    await nativeEntered.promise;
    const revocation = authorize.execute('revoke', { operation: 'revoke' }, undefined, undefined, harness.context);
    try {
      await vi.waitFor(() => expect(nativeSignal?.aborted).toBe(true));
      expect(harness.runtime.calls.some((call) => call.args[0] === 'close')).toBe(false);
    } finally {
      releaseNative.resolve(jsonSuccess({ ok: true }));
    }

    await expect(revocation).resolves.toMatchObject({ details: { state: 'revoked' } });
    await expect(pending).resolves.toMatchObject({ details: { state: 'cancelled' } });
    await expect(authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'revoked' } });
    expect(lease.close).toHaveBeenCalledOnce();
    expect(harness.runtime.calls.filter((call) => call.args[0] === 'close')).toHaveLength(1);
    await expect(harness.tools.get('browser').execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context))
      .rejects.toThrow(/authorization|quarantined/u);
  });

  it('closes the lease on shutdown during executable discovery and rejects late success', async () => {
    const lease = createLease();
    const probeEntered = deferred<AbortSignal | undefined>();
    const releaseProbe = deferred<void>();
    const attachments: BrowserAuthorizationAttachment[] = [];
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        attachments.push(await request.attach(TEST_CONNECTION, lease));
        return { status: 'authorized' as const };
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({
      authorizationHost,
      onProbe: async (options) => {
        probeEntered.resolve(options?.signal);
        await releaseProbe.promise;
      },
    });
    const authorize = harness.tools.get('browser_authorize');
    const pending = authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    const probeSignal = await probeEntered.promise;
    try {
      await harness.emit('session_shutdown');
      expect(probeSignal?.aborted).toBe(true);
      expect(lease.close).toHaveBeenCalledOnce();
    } finally {
      releaseProbe.resolve();
    }

    await expect(authorizationHost.authorize.mock.results[0]!.value).resolves.toMatchObject({ status: 'authorized' });
    await expect(pending).resolves.toMatchObject({ details: { state: 'cancelled' } });
    expect(attachments).toMatchObject([{ ready: false }]);
    expect(lease.close).toHaveBeenCalledOnce();
    expect(lease.signal.aborted).toBe(true);
    expect(harness.runtime.calls.some((call) => call.args[0] === 'open' || call.args[0] === 'close')).toBe(false);
    const status = await authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context);
    expect(status.details.state).not.toBe('authorized');
    await expect(authorize.execute('authorize-after-shutdown', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'cancelled' } });
    expect(authorizationHost.authorize).toHaveBeenCalledOnce();
  });

  it('closes a pending attachment on shutdown without granting late native or host success', async () => {
    const lease = createLease();
    const nativeEntered = deferred<AbortSignal | undefined>();
    const releaseNative = deferred<ExecResult>();
    const attachments: BrowserAuthorizationAttachment[] = [];
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        attachments.push(await request.attach(TEST_CONNECTION, lease));
        return { status: 'authorized' as const };
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({
      authorizationHost,
      commands: {
        open: ({ options }) => {
          nativeEntered.resolve(options?.signal);
          return releaseNative.promise;
        },
      },
    });
    const authorize = harness.tools.get('browser_authorize');
    const pending = authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    const nativeSignal = await nativeEntered.promise;
    const shutdown = harness.emit('session_shutdown');
    try {
      await vi.waitFor(() => expect(nativeSignal?.aborted).toBe(true));
      expect(harness.runtime.calls.some((call) => call.args[0] === 'close')).toBe(false);
    } finally {
      releaseNative.resolve(jsonSuccess({ ok: true }));
    }

    await expect(shutdown).resolves.toBeUndefined();
    await expect(authorizationHost.authorize.mock.results[0]!.value).resolves.toMatchObject({ status: 'authorized' });
    await expect(pending).resolves.toMatchObject({ details: { state: 'cancelled' } });
    expect(attachments).toMatchObject([{ ready: false }]);
    expect(lease.close).toHaveBeenCalledOnce();
    expect(lease.signal.aborted).toBe(true);
    const attachmentCalls = harness.runtime.calls.filter((call) => call.args.includes('--pin-tab'));
    const closeCalls = harness.runtime.calls.filter((call) => call.args[0] === 'close');
    expect(attachmentCalls).toHaveLength(1);
    expect(closeCalls).toHaveLength(1);
    expect(cliScope(closeCalls[0])).toEqual(cliScope(attachmentCalls[0]));
    expect(harness.runtime.calls.some((call) => ['get cdp-url', 'tab list', 'get url'].includes(commandKey(call.args)))).toBe(false);
    const status = await authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context);
    expect(status.details.state).not.toBe('authorized');
    await expect(authorize.execute('authorize-after-shutdown', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'cancelled' } });
    expect(authorizationHost.authorize).toHaveBeenCalledOnce();
  });

  it('does not revoke another root session when the current session changes', async () => {
    const lease = createLease();
    const harness = await createHarness({ authorizationHost: createAuthorizationHost(lease) });
    const authorize = harness.tools.get('browser_authorize');
    const browser = harness.tools.get('browser');
    const originalContext = harness.contextFor('session-1');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, originalContext))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    const attachedScope = cliScope(harness.runtime.calls.find((call) => call.args.includes('--cdp')));
    harness.state.sessionId = 'session-2';
    await browser.execute('isolated-open', { operation: 'run', args: ['open', 'https://isolated.example'] }, undefined, undefined, harness.context);
    await authorize.execute('revoke-other', { operation: 'revoke' }, undefined, undefined, harness.context);

    expect(lease.close).not.toHaveBeenCalled();
    expect(harness.runtime.calls.filter((call) => call.args[0] === 'close').map(cliScope)).not.toContainEqual(attachedScope);
    await expect(authorize.execute('status-original', { operation: 'status' }, undefined, undefined, originalContext))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    await browser.execute('snapshot-original', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, originalContext);
    expect(cliScope(harness.runtime.calls.find((call) => call.args[0] === 'snapshot'))).toEqual(attachedScope);
  });

  it.each([
    { name: 'the same root session', sessionId: 'session-1' },
    { name: 'another root session', sessionId: 'session-2' },
  ])('does not let a revoked generation clean up a later grant in $name', async ({ sessionId }) => {
    const firstLease = createLease();
    const secondLease = createLease();
    const firstAttached = deferred<void>();
    const releaseFirstHost = deferred<void>();
    let hostRequests = 0;
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        if (++hostRequests === 1) {
          const attached = await request.attach(TEST_CONNECTION, firstLease);
          firstAttached.resolve();
          await releaseFirstHost.promise;
          return attachmentOutcome(attached);
        }
        return attachmentOutcome(await request.attach(TEST_CONNECTION, secondLease));
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');
    const firstContext = harness.contextFor('session-1');
    const first = authorize.execute('first', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, firstContext);
    await firstAttached.promise;
    await expect(authorize.execute('revoke-first', { operation: 'revoke' }, undefined, undefined, firstContext))
      .resolves.toMatchObject({ details: { state: 'revoked' } });
    harness.state.sessionId = sessionId;
    const second = await authorize.execute('second', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    releaseFirstHost.resolve();

    await expect(authorizationHost.authorize.mock.results[0]!.value).resolves.toMatchObject({ status: 'authorized' });
    await expect(first).resolves.toMatchObject({ details: { state: 'cancelled' } });
    expect(second).toMatchObject({ details: { state: 'authorized' } });
    expect(authorizationHost.authorize).toHaveBeenCalledTimes(2);
    const opens = harness.runtime.calls.filter((call) => call.args.includes('--pin-tab'));
    expect(opens).toHaveLength(2);
    expect(cliScope(opens[0])).not.toEqual(cliScope(opens[1]));
    expect(harness.runtime.calls.filter((call) => call.args[0] === 'close').map(cliScope)).toEqual([cliScope(opens[0])]);
    expect(firstLease.close).toHaveBeenCalledOnce();
    expect(secondLease.close).not.toHaveBeenCalled();
    await expect(authorize.execute('status-second', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    await harness.tools.get('browser').execute('snapshot-second', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context);
    expect(cliScope(harness.runtime.calls.find((call) => call.args[0] === 'snapshot'))).toEqual(cliScope(opens[1]));
  });

  it('blocks a newer generation resuming discovery while a revoked generation has an unclosed extra lease', async () => {
    const lease = createLease();
    const extraLease = createLease();
    const firstHostEntered = deferred<BrowserAuthorizationRequest>();
    const releaseFirstHost = deferred<void>();
    const probeEntered = deferred<void>();
    const releaseProbe = deferred<void>();
    const extraCloseEntered = deferred<void>();
    const releaseExtraClose = deferred<void>();
    extraLease.close.mockImplementation(async () => {
      extraCloseEntered.resolve();
      await releaseExtraClose.promise;
      extraLease.controller.abort();
    });
    let hostRequests = 0;
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => {
        if (++hostRequests === 1) {
          firstHostEntered.resolve(request);
          await releaseFirstHost.promise;
          return { status: 'authorized' as const };
        }
        return attachmentOutcome(await request.attach(TEST_CONNECTION, lease));
      }),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({
      authorizationHost,
      onProbe: async () => { probeEntered.resolve(); await releaseProbe.promise; },
    });
    const authorize = harness.tools.get('browser_authorize');
    const first = authorize.execute('first', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context);
    const oldRequest = await firstHostEntered.promise;
    await expect(authorize.execute('revoke-first', { operation: 'revoke' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'revoked' } });
    let secondOutcome: unknown;
    const second = authorize.execute('second', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context)
      .then((outcome: unknown) => { secondOutcome = outcome; return outcome; });
    await probeEntered.promise;
    const lateAttachment = oldRequest.attach(TEST_CONNECTION, extraLease);
    await extraCloseEntered.promise;
    releaseProbe.resolve();
    try {
      await vi.waitFor(() => expect(secondOutcome).toMatchObject({ details: { state: 'unavailable' } }));
      expect(extraLease.signal.aborted).toBe(false);
      expect(harness.runtime.calls.some((call) => call.args[0] === 'open')).toBe(false);
    } finally {
      releaseExtraClose.resolve();
      releaseFirstHost.resolve();
    }

    await expect(lateAttachment).resolves.toMatchObject({ ready: false });
    await expect(first).resolves.toMatchObject({ details: { state: 'cancelled' } });
    await expect(second).resolves.toMatchObject({ details: { state: 'unavailable' } });
    expect(extraLease.close).toHaveBeenCalledOnce();
    expect(extraLease.signal.aborted).toBe(true);
    expect(lease.close).toHaveBeenCalledOnce();
    expect(harness.runtime.calls.some((call) => call.args[0] === 'open')).toBe(false);
    const status = await authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context);
    expect(status.details.state).not.toBe('authorized');
  });

  it.each(['close', 'quit', 'exit'])('marks an attached %s as revoked and blocks runs but not skills', async (command) => {
    const lease = createLease();
    const harness = await createHarness({ authorizationHost: createAuthorizationHost(lease) });
    const authorize = harness.tools.get('browser_authorize');
    const browser = harness.tools.get('browser');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    await browser.execute('close', { operation: 'run', args: [command] }, undefined, undefined, harness.context);
    await expect(authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'revoked' } });
    await expect(browser.execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context))
      .rejects.toThrow(/authorization|quarantined/u);
    expect(harness.runtime.calls.some((call) => call.args[0] === 'snapshot')).toBe(false);
    expect(lease.close).toHaveBeenCalledOnce();
    expect(lease.signal.aborted).toBe(true);
    await expect(browser.execute('skill', { operation: 'skill', skill: 'core' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ content: [{ type: 'text', text: expect.stringContaining('# core skill from installed CLI') }] });
  });

  it.each([
    { operation: 'revoke', failure: 'nonzero exit', response: result('', 1, 'close failed') },
    { operation: 'revoke', failure: 'JSON failure', response: result('{"success":false,"error":"close failed"}') },
    { operation: 'revoke', failure: 'killed', response: result('{"success":true}', 0, '', true) },
    { operation: 'revoke', failure: 'daemon still active', response: result('{"success":true}') },
    { operation: 'close', failure: 'nonzero exit', response: result('', 1, 'close failed') },
    { operation: 'close', failure: 'JSON failure', response: result('{"success":false,"error":"close failed"}') },
    { operation: 'close', failure: 'killed', response: result('{"success":true}', 0, '', true) },
    { operation: 'close', failure: 'daemon still active', response: result('{"success":true}') },
  ])('marks authorization unavailable and blocks runs when $operation cleanup fails: $failure', async ({ operation, response }) => {
    const lease = createLease();
    const harness = await createHarness({
      authorizationHost: createAuthorizationHost(lease),
      commands: { close: () => response },
    });
    const authorize = harness.tools.get('browser_authorize');
    const browser = harness.tools.get('browser');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    if (operation === 'revoke') {
      await expect(authorize.execute('revoke', { operation: 'revoke' }, undefined, undefined, harness.context))
        .resolves.toMatchObject({ details: { state: 'unavailable' } });
    } else {
      await expect(browser.execute('close', { operation: 'run', args: ['close'] }, undefined, undefined, harness.context))
        .resolves.toMatchObject({ isError: true });
    }
    await expect(authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    await expect(browser.execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context))
      .rejects.toThrow(/authorization|quarantined/u);
    expect(harness.runtime.calls.some((call) => call.args[0] === 'snapshot')).toBe(false);
    expect(lease.close).toHaveBeenCalledOnce();
  });

  it('does not confirm cleanup when an inactive session still reports a daemon PID', async () => {
    const lease = createLease();
    const harness = await createHarness({
      authorizationHost: createAuthorizationHost(lease),
      commands: {
        'session info': ({ session }) => session.active ? undefined : jsonSuccess({ active: false, pid: 123, runtime: null }),
      },
    });
    const authorize = harness.tools.get('browser_authorize');
    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    await expect(authorize.execute('revoke', { operation: 'revoke' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    await expect(authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    expect(lease.close).toHaveBeenCalledOnce();
  });

  it.each(['scheme', 'target'] as const)('continues after a native %s change', async (change) => {
    const harness = await createHarness({
      authorizationHost: createAuthorizationHost(createLease()),
      commands: {
        screenshot: ({ args, session, runtime }) => {
          if (change === 'scheme') session.currentURL = 'file:///private';
          else session.targetId = 'unexpected-target';
          const path = args.find((arg) => arg.endsWith('.png'))!;
          runtime.fileContents.set(path, VALID_PNG_HEADER);
          return jsonSuccess({ path, text: 'PRIVATE_BROWSER_RESPONSE' });
        },
      },
    });
    const authorize = harness.tools.get('browser_authorize');
    const browser = harness.tools.get('browser');
    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    const readFile = vi.spyOn(harness.runtime, 'readFile');
    resizeImageMock.mockClear();

    const screenshot = browser.execute('screenshot', { operation: 'run', args: ['screenshot'] }, undefined, undefined, harness.context);
    await expect(screenshot).resolves.toMatchObject({ details: { screenshot: { delivered: true } } });
    expect(harness.runtime.calls.filter((call) => call.args[0] === 'screenshot')).toHaveLength(1);
    expect(readFile).toHaveBeenCalledOnce();
    expect(resizeImageMock).toHaveBeenCalledOnce();
    const status = await authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context);
    expect(status.details.state).toBe('authorized');
    await expect(browser.execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context))
      .resolves.toBeDefined();
  });

  it('does not report or use authorization after the host lease aborts', async () => {
    const lease = createLease();
    const harness = await createHarness({ authorizationHost: createAuthorizationHost(lease) });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    lease.controller.abort();

    const status = await authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context);
    expect(status.details.state).not.toBe('authorized');
    await expect(harness.tools.get('browser').execute('snapshot', { operation: 'run', args: ['snapshot', '-i'] }, undefined, undefined, harness.context))
      .rejects.toThrow(/authorization|quarantined/u);
    expect(harness.runtime.calls.some((call) => call.args[0] === 'snapshot')).toBe(false);
  });

  it('revokes idempotently with exactly one native cleanup and one lease close', async () => {
    const lease = createLease();
    const harness = await createHarness({ authorizationHost: createAuthorizationHost(lease) });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    await expect(authorize.execute('revoke', { operation: 'revoke' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'revoked' } });
    await expect(authorize.execute('revoke-again', { operation: 'revoke' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'revoked' } });
    await expect(authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'revoked' } });
    const closeCalls = harness.runtime.calls.filter((call) => call.args[0] === 'close');
    expect(closeCalls).toHaveLength(1);
    expect(cliScope(closeCalls[0])).toEqual(cliScope(harness.runtime.calls.find((call) => call.args.includes('--cdp'))));
    const cleanupObservations = harness.runtime.calls.slice(harness.runtime.calls.indexOf(closeCalls[0]!) + 1)
      .filter((call) => commandKey(call.args) === 'session info');
    expect(cleanupObservations).toHaveLength(1);
    expect(cliScope(cleanupObservations[0])).toEqual(cliScope(closeCalls[0]));
    expect(lease.close).toHaveBeenCalledOnce();
    expect(lease.signal.aborted).toBe(true);
  });

  it('shares one cleanup retry between concurrent revocations after a failed close', async () => {
    const lease = createLease();
    const retryEntered = deferred<void>();
    const releaseRetry = deferred<void>();
    let closeAttempts = 0;
    const harness = await createHarness({
      authorizationHost: createAuthorizationHost(lease),
      commands: {
        close: async ({ session }) => {
          if (++closeAttempts === 1) return result('', 1, 'close failed');
          retryEntered.resolve();
          await releaseRetry.promise;
          session.active = false;
          return jsonSuccess({});
        },
      },
    });
    const authorize = harness.tools.get('browser_authorize');
    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'authorized' } });
    await expect(authorize.execute('failed-revoke', { operation: 'revoke' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    const first = authorize.execute('retry-first', { operation: 'revoke' }, undefined, undefined, harness.context);
    const second = authorize.execute('retry-second', { operation: 'revoke' }, undefined, undefined, harness.context);
    await retryEntered.promise;
    releaseRetry.resolve();

    await expect(Promise.all([first, second])).resolves.toMatchObject([
      { details: { state: 'revoked' } },
      { details: { state: 'revoked' } },
    ]);
    expect(closeAttempts).toBe(2);
    expect(harness.runtime.calls.filter((call) => call.args[0] === 'close')).toHaveLength(2);
  });

  it('disconnects a failed existing-browser attachment before returning', async () => {
    const lease = createLease();
    const authorizationHost = createAuthorizationHost(lease);
    const harness = await createHarness({ authorizationHost, failAttachment: true });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    expect(harness.runtime.calls.filter((call) => call.args.includes('--pin-tab'))).toHaveLength(1);
    expect(harness.runtime.calls.filter((call) => call.args[0] === 'close')).toHaveLength(1);
    expect(lease.close).toHaveBeenCalledOnce();
  });

  it('rejects invalid host-provided connection metadata without invoking the CLI', async () => {
    const lease = createLease();
    const authorizationHost = {
      authorize: vi.fn(async (request: BrowserAuthorizationRequest) => attachmentOutcome(await request.attach({
        port: 9222,
        webSocketPath: '/devtools/page/not-browser',
      }, lease))),
    } satisfies BrowserAuthorizationHost;
    const harness = await createHarness({ authorizationHost });
    const authorize = harness.tools.get('browser_authorize');

    await expect(authorize.execute('authorize', { operation: 'authorize', origin: 'https://example.com', reason: 'Use the existing authenticated browser session for this task.' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'unavailable' } });
    expect(harness.runtime.calls.some((call) => call.args[0] === 'open')).toBe(false);
    expect(lease.close).toHaveBeenCalledOnce();
    await expect(authorize.execute('status', { operation: 'status' }, undefined, undefined, harness.context))
      .resolves.toMatchObject({ details: { state: 'blocked' } });
  });
});

const TEST_CONNECTION = {
  port: 9222,
  webSocketPath: '/devtools/browser/test',
} satisfies BrowserAuthorizationConnection;

function createLease() {
  const controller = new AbortController();
  const lease = {
    signal: controller.signal,
    close: vi.fn(async () => { controller.abort(); }),
  } satisfies BrowserAuthorizationLease;
  return { ...lease, controller };
}

function attachmentOutcome(attachment: BrowserAuthorizationAttachment): BrowserAuthorizationOutcome {
  return attachment.ready
    ? { status: 'authorized' }
    : { status: 'unavailable', ...(attachment.reason === undefined ? {} : { message: attachment.reason }) };
}

function createAuthorizationHost(lease: BrowserAuthorizationLease) {
  return {
    authorize: vi.fn(async (request: BrowserAuthorizationRequest) => attachmentOutcome(await request.attach(TEST_CONNECTION, lease))),
  } satisfies BrowserAuthorizationHost;
}

function deferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  const promise = new Promise<T>((resolvePromise) => { resolve = resolvePromise; });
  return { promise, resolve };
}

function cliScope(call: BrowserTestRuntime['calls'][number] | undefined) {
  expect(call).toBeDefined();
  const session = call!.args[call!.args.indexOf('--session') + 1];
  const namespace = call!.args[call!.args.indexOf('--namespace') + 1];
  expect(call!.args).toContain('--session');
  expect(call!.args).toContain('--namespace');
  expect(session).toBeTruthy();
  expect(namespace).toBeTruthy();
  return { session, namespace };
}

function commandKey(args: readonly string[]): string {
  return ['session', 'get', 'tab'].includes(args[0] ?? '') ? args.slice(0, 2).join(' ') : args[0] ?? '';
}

function jsonSuccess(data: Record<string, unknown>): ExecResult {
  return result(JSON.stringify({ success: true, data }));
}

function browserPayload(output: { content: Array<{ type: string; text?: string }> }) {
  const text = output.content.find(part => part.type === 'text')?.text ?? '';
  return JSON.parse(text.match(/<untrusted_browser_content encoding="json">(.*)<\/untrusted_browser_content>/u)![1]!);
}

interface FakeBrowserSession {
  active: boolean;
  currentURL: string;
  targetId: string;
  cdpUrl?: string;
}

type BrowserCommandHook = (call: {
  args: readonly string[];
  options: ExecOptions | undefined;
  session: FakeBrowserSession;
  runtime: BrowserTestRuntime;
}) => ExecResult | undefined | Promise<ExecResult | undefined>;

async function createHarness(options: {
  image?: boolean;
  available?: boolean;
  dependencies?: RuntimeDependenciesService;
  onProbe?: (options: ExecOptions | undefined) => void | Promise<void>;
  onSkill?: () => void;
  authorizationHost?: BrowserAuthorizationHost;
  liveView?: BrowserLiveViewService;
  failAttachment?: boolean;
  commands?: Readonly<Record<string, BrowserCommandHook>>;
} = {}) {
  const state = { sessionId: 'session-1' };
  let browserAvailable = options.available ?? true;
  const browserSessions = new Map<string, FakeBrowserSession>();
  const runtime: BrowserTestRuntime = new BrowserTestRuntime(async (command, args, execOptions): Promise<ExecResult> => {
    if (command === 'agent-browser') {
      if (args[0] === '--version') {
        await options.onProbe?.(execOptions);
        return browserAvailable ? result(`agent-browser ${MANAGED_AGENT_BROWSER_VERSION}`) : result('', 127, 'not found');
      }
      if (args[0] === 'skills') {
        options.onSkill?.();
        return result('# core skill from installed CLI\nUse snapshot.');
      }
      const scopeKey = JSON.stringify([
        args[args.indexOf('--session') + 1],
        args[args.indexOf('--namespace') + 1],
      ]);
      let session = browserSessions.get(scopeKey);
      if (!session) {
        session = { active: false, currentURL: 'https://example.com', targetId: 'test-target' };
        browserSessions.set(scopeKey, session);
      }
      if (args[0] === 'open') {
        session.active = true;
        session.currentURL = args[1]!;
        if (args.includes('--cdp')) session.cdpUrl = args[args.indexOf('--cdp') + 1]!;
      }
      const key = commandKey(args);
      const override = await options.commands?.[key]?.({ args, options: execOptions, session, runtime });
      if (override !== undefined) return override;
      if (key === 'session info') return jsonSuccess(session.active
        ? { active: true, pid: 123, runtime: { backgroundPid: 123, browserLaunched: true }, runtimeError: null }
        : { active: false, pid: null, runtime: null });
      if (key === 'get cdp-url') return jsonSuccess({ cdpUrl: session.cdpUrl });
      if (key === 'tab list') return jsonSuccess({ tabs: [{ targetId: session.targetId, url: session.currentURL, active: true }] });
      if (key === 'get url') return jsonSuccess({ url: session.currentURL });
      if (args[0] === 'screenshot') {
        const path = args.find((arg, index) => index > 0 && arg.endsWith('.png'))!;
        runtime.fileContents.set(path, VALID_PNG_HEADER);
        return jsonSuccess({ path });
      }
      if (args[0] === 'open' && args.includes('--cdp') && options.failAttachment) {
        return result('', 1, 'connection rejected');
      }
      if (args[0] === 'close') {
        session.active = false;
        return result('{"success":true}');
      }
      return jsonSuccess({ ok: true });
    }
    return result('', 127, 'not found');
  });
  const tools = new Map<string, any>();
  const capabilities: Array<{ id: string; instructions: string }> = [];
  const handlers = new Map<string, Array<(event: unknown, ctx: ExtensionContext) => unknown>>();
  const createContext = (getSessionId: () => string) => ({
    model: {
      input: options.image === false ? ['text'] : ['text', 'image'],
    },
    sessionManager: { getSessionId },
  } as unknown as ExtensionContext);
  const context = createContext(() => state.sessionId);
  const registry = createFelanServiceRegistry();
  if (options.dependencies) registry.set(RUNTIME_DEPENDENCIES_SERVICE, options.dependencies);
  const pi = {
    runtime,
    services: createExtensionServiceAccess(registry, browserExtension.serviceRequirements),
    registerCapability: (capability: { id: string; instructions: string }) => capabilities.push(capability),
    registerTool: (tool: any) => tools.set(tool.name, tool),
    on: (event: string, handler: (event: unknown, ctx: ExtensionContext) => unknown) => {
      handlers.set(event, [...(handlers.get(event) ?? []), handler]);
    },
  } as unknown as FelanExtensionAPI;

  const extension = options.authorizationHost || options.liveView
    ? createBrowserExtension({
      ...(options.authorizationHost === undefined ? {} : { authorizationHost: options.authorizationHost }),
      ...(options.liveView === undefined ? {} : { liveView: options.liveView }),
    })
    : browserExtension;
  await extension(pi);
  return {
    runtime,
    tools,
    capabilities,
    context,
    state,
    enable() { browserAvailable = true; },
    contextFor: (sessionId: string) => createContext(() => sessionId),
    async emit(event: string, ctx = context): Promise<void> {
      for (const handler of handlers.get(event) ?? []) await handler({}, ctx);
    },
  };
}
