import { link, mkdir, mkdtemp, readFile, rename, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { AgentRuntime } from '@felan-ai/agent-core';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { assertAgentBrowserEnvironment, inspectChromeRemoteDebugging, parseDevToolsActivePort } from '../src/providers/browser/chrome-devtools.js';

const directories: string[] = [];
afterEach(async () => { await Promise.all(directories.splice(0).map(path => rm(path, { recursive: true, force: true }))); });

describe('Chrome debugging preflight', () => {
  it.each(['AGENT_BROWSER_IDLE_TIMEOUT_MS', 'agent_browser_idle_timeout_ms'])('permits the inherited %s fallback', name => {
    expect(() => assertAgentBrowserEnvironment({ [name]: '600000', PATH: '/usr/bin' })).not.toThrow();
  });

  it.each(['AGENT_BROWSER_CDP', 'AGENT_BROWSER_AUTO_CONNECT', 'AGENT_BROWSER_EXECUTABLE_PATH', 'agent_browser_session'])('rejects inherited %s', name => {
    expect(() => assertAgentBrowserEnvironment({ AGENT_BROWSER_IDLE_TIMEOUT_MS: '600000', [name]: '' }))
      .toThrow('inherited agent-browser configuration');
  });

  it.each(['/devtools/browser', '/devtools/browser/test-id'])('accepts browser path %s', (webSocketPath) => {
    expect(parseDevToolsActivePort(`9222\n${webSocketPath}\n`)).toEqual({ port: 9222, webSocketPath });
  });

  it.each(['', '0\n/devtools/browser/id', '65536\n/devtools/browser/id', '9222x\n/devtools/browser/id',
    '9222\n/devtools/page/id', '9222\n/devtools/browser/id\nextra', '9222\n/devtools/browser/id?secret=x',
    '9222\n/devtools/browser/..', '9222\n/devtools/browser/.'])('rejects unsafe metadata %j', value => {
    expect(parseDevToolsActivePort(value)).toBeUndefined();
  });

  // These fixtures emulate macOS ownership and symlinks, which Windows cannot verify.
  describe.skipIf(process.platform === 'win32')('macOS filesystem metadata', () => {
  it('uses root metadata only when its port belongs to the intended Chrome', async () => {
    const fixture = await setup();
    await writeFile(fixture.portFile, '4141\n/devtools/browser/live\n');
    await expect(fixture.inspect()).resolves.toEqual({ state: 'ready', processId: 123, connection: { port: 4141, webSocketPath: '/devtools/browser/live' } });
    expect(fixture.run).toHaveBeenCalledTimes(5);
  });

  it('uses the sole verified listener when the port file is missing, without probing it', async () => {
    const fixture = await setup();
    await expect(fixture.inspect()).resolves.toEqual({ state: 'ready', processId: 123, connection: { port: 4141, webSocketPath: '/devtools/browser' } });
    expect(fixture.run.mock.calls.every(([command]) => ['/usr/bin/pgrep', '/bin/ps', '/usr/sbin/lsof', '/usr/bin/plutil'].includes(command))).toBe(true);
  });

  it('ignores stale root and profile-level port hints without deleting them', async () => {
    const fixture = await setup();
    await writeFile(fixture.portFile, '5151\n/devtools/browser/stale\n');
    await mkdir(join(fixture.root, 'Default'));
    const profileFile = join(fixture.root, 'Default', 'DevToolsActivePort');
    await writeFile(profileFile, '6161\n/devtools/browser/profile\n');
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'ready', connection: { port: 4141, webSocketPath: '/devtools/browser' } });
    expect(await readFile(fixture.portFile, 'utf8')).toContain('5151');
    expect(await readFile(profileFile, 'utf8')).toContain('6161');
  });

  it('distinguishes disabled from enabled-but-unavailable', async () => {
    const fixture = await setup();
    fixture.state.listeners = '';
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('enabled') });
    await fixture.preferences(false);
    await expect(fixture.inspect()).resolves.toEqual({ state: 'disabled', processId: 123, applicationPath: '/Applications/Google Chrome.app' });
  });

  it('does not call a live listener disabled when persisted settings disagree', async () => {
    const fixture = await setup();
    await fixture.preferences(false);
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('disagree') });
  });

  it('does not guess among multiple listeners or accept another process listener', async () => {
    const fixture = await setup();
    fixture.state.listeners += '\nn127.0.0.1:4242';
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('multiple') });
    fixture.state.listeners = 'p999\nn127.0.0.1:4141\np123';
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable' });
  });

  it('does not guess a Chrome instance, user or custom data directory', async () => {
    const fixture = await setup();
    const initial = fixture.state.processes;
    fixture.state.processes = '';
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable' });
    fixture.state.processes = `${initial}\n${initial.replace('123 ', '124 ')}`;
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable' });
    fixture.state.pids = '123\nnot-a-pid';
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('ownership') });
    fixture.state.pids = undefined;
    fixture.state.processes = `123 ${fixture.uid + 1} ${CHROME}`;
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable' });
    fixture.state.processes = initial;
    fixture.state.command = `${CHROME} --user-data-dir=/not-the-personal-profile`;
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('Custom') });
  });

  it('rejects older Chrome and legacy debugging mode instead of silently attaching', async () => {
    const fixture = await setup();
    fixture.state.version = '143.0.0.0';
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('144') });
    fixture.state.version = '152.0.0.0';
    fixture.state.command = `${CHROME} --remote-debugging-port=4141`;
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('command-line') });
  });

  it('fails closed on a symlink, oversized file or foreign ownership', async () => {
    const fixture = await setup();
    const outside = join(fixture.home, 'outside');
    await writeFile(outside, '4141\n/devtools/browser/private\n');
    await symlink(outside, fixture.portFile);
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable' });
    await rm(fixture.portFile);
    await writeFile(fixture.portFile, 'x'.repeat(4_097));
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable' });
    await rm(fixture.portFile);
    fixture.state.processes = `123 ${fixture.uid + 1} ${CHROME}`;
    await expect(inspectChromeRemoteDebugging(new AbortController().signal, { ...fixture.options, userId: fixture.uid + 1 })).resolves.toMatchObject({ state: 'unavailable' });
  });

  it('rejects a redirected default data root even when its metadata is user-owned', async () => {
    const fixture = await setup();
    const redirected = join(fixture.home, 'redirected');
    await rename(fixture.root, redirected);
    await symlink(redirected, fixture.root);
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('ownership or location') });
  });

  it('rejects hard-linked setup metadata before reading its content', async () => {
    const fixture = await setup();
    const outside = join(fixture.home, 'outside-port');
    await writeFile(outside, '4141\n/devtools/browser/linked\n');
    await link(outside, fixture.portFile);
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable' });
  });

  it('rejects redirection through a parent of the default data root', async () => {
    const fixture = await setup();
    const google = join(fixture.root, '..');
    const redirected = join(fixture.home, 'redirected-google');
    await rename(google, redirected);
    await symlink(redirected, google);
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('ownership or location') });
  });

  it.each(['null', '[]', '{"devtools":"invalid"}', '{"devtools":{"remote_debugging":{"user-enabled":"yes"}}}', 'not json'])('rejects malformed setup state without exposing it', async content => {
    const fixture = await setup();
    await writeFile(join(fixture.root, 'Local State'), content);
    const outcome = await fixture.inspect();
    expect(outcome.state).toBe('unavailable');
    expect(JSON.stringify(outcome)).not.toContain(fixture.home);
  });

  it('finds Chrome on a busy machine whose full process table exceeds the inspection output limit', async () => {
    const fixture = await setup();
    const uid = fixture.uid;
    const helpers = Array.from({ length: 2_000 }, (_, index) =>
      `${1_000 + index} ${uid} /Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/152.0.0.0/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)`);
    const table = [`123 ${uid} ${CHROME}`, ...helpers];
    const exec = vi.fn(async (command: string, args: readonly string[], options: { maxOutputBytes?: number }) => {
      let stdout = '';
      if (command === '/usr/bin/pgrep') stdout = table.filter(line => line.endsWith('/Google Chrome')).map(line => line.split(' ')[0]).join('\n');
      else if (command === '/bin/ps' && args.includes('-u')) stdout = table.join('\n');
      else if (command === '/bin/ps' && args.includes('command=')) stdout = CHROME;
      else if (command === '/bin/ps') stdout = table.filter(line => args[args.indexOf('-p') + 1]!.split(',').includes(line.split(' ')[0]!)).join('\n');
      else if (command === '/usr/bin/plutil') stdout = '152.0.0.0';
      else if (command === '/usr/sbin/lsof') stdout = 'p123\nn127.0.0.1:4141';
      const limit = options.maxOutputBytes ?? Number.POSITIVE_INFINITY;
      const truncated = Buffer.byteLength(stdout) > limit;
      return { stdout: truncated ? stdout.slice(0, limit) : stdout, stderr: '', code: 0, killed: false, ...(truncated ? { truncated } : {}) };
    });
    expect(Buffer.byteLength(table.join('\n'))).toBeGreaterThan(65_536);
    const runtime = { kind: 'host', exec } as unknown as AgentRuntime;
    const { run: _run, ...options } = fixture.options;
    await expect(inspectChromeRemoteDebugging(new AbortController().signal, { ...options, runtime }))
      .resolves.toEqual({ state: 'ready', processId: 123, connection: { port: 4141, webSocketPath: '/devtools/browser' } });
    expect(exec.mock.calls.some(([command, args]) => command === '/bin/ps' && args.includes('-u'))).toBe(false);
  });

  it('treats no matching Chrome process as not running', async () => {
    const fixture = await setup();
    fixture.state.processes = '';
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('not running') });
    expect(fixture.run.mock.calls.map(([command]) => command)).toEqual(['/usr/bin/pgrep']);
  });

  it('respects policy and rejects ambient agent-browser configuration before inspection', async () => {
    const fixture = await setup();
    await writeFile(join(fixture.root, 'Local State'), '{"devtools":{"remote_debugging":{"allowed":false,"user-enabled":true}}}');
    await expect(fixture.inspect()).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('policy') });
    fixture.run.mockClear();
    await expect(inspectChromeRemoteDebugging(new AbortController().signal, { ...fixture.options, environment: { AGENT_BROWSER_AUTO_CONNECT: '' } })).resolves.toMatchObject({ state: 'unavailable' });
    expect(fixture.run).not.toHaveBeenCalled();
  });
  });

  it.each(['linux', 'win32'] as const)('fails closed where ownership cannot be verified on %s', async operatingSystem => {
    const run = vi.fn();
    await expect(inspectChromeRemoteDebugging(new AbortController().signal, { operatingSystem, environment: {}, run })).resolves.toMatchObject({ state: 'unavailable', reason: expect.stringContaining('only on macOS') });
    expect(run).not.toHaveBeenCalled();
  });

  it('propagates cancellation without inspecting Chrome', async () => {
    const controller = new AbortController();
    controller.abort();
    const run = vi.fn();
    await expect(inspectChromeRemoteDebugging(controller.signal, { run })).rejects.toThrow();
    expect(run).not.toHaveBeenCalled();
  });
});

const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';

async function setup() {
  const home = await mkdtemp(join(tmpdir(), 'felan-chrome-test-'));
  directories.push(home);
  const root = join(home, 'Library', 'Application Support', 'Google', 'Chrome');
  await mkdir(root, { recursive: true });
  const uid = process.getuid?.() ?? 0;
  const state: { processes: string; pids?: string; command: string; version: string; listeners: string } = { processes: `123 ${uid} ${CHROME}`, command: CHROME, version: '152.0.0.0', listeners: 'p123\nn127.0.0.1:4141' };
  const run = vi.fn(async (command: string, args: readonly string[], _signal: AbortSignal) => {
    if (command === '/usr/bin/pgrep') return state.pids ?? state.processes.split('\n').map(line => line.trim().split(/\s+/u)[0]).filter(Boolean).join('\n');
    if (command === '/usr/sbin/lsof') return state.listeners;
    if (command === '/usr/bin/plutil') return state.version;
    return args.includes('command=') ? state.command : state.processes;
  });
  const preferences = (enabled: boolean) => writeFile(join(root, 'Local State'), JSON.stringify({ devtools: { remote_debugging: { 'user-enabled': enabled } } }));
  await preferences(true);
  const options = { homeDirectory: home, environment: {}, operatingSystem: 'darwin' as const, userId: uid, run };
  return { home, root, uid, run, state, options, preferences, portFile: join(root, 'DevToolsActivePort'), inspect: () => inspectChromeRemoteDebugging(new AbortController().signal, options) };
}
