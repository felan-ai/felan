import { expect, it, vi } from 'vitest';
import type { SessionClient, SessionClientOptions } from '../src/client/client.js';
import { runDaemonFelan } from '../src/client-application.js';
import { submitTuiInput } from '../src/tui/commands.js';
import { TuiSessionController } from '../src/tui/controller.js';
import type { NavigationDialogs } from '../src/tui/session-navigator.js';

const holding = { stopModes: ['drain', 'force', 'hold'], holdsRuns: true };

function command(host: Record<string, unknown>) {
  const request = vi.fn(async () => ({ outcome: 'accepted', result: { daemonVersion: 'fixture', state: 'ready',
    active: { sessions: 2, runs: 2, work: 3, attachments: 1 }, setupNeeds: [], ...host } }));
  const client = { status: 'ready', capabilities: { operations: ['host.status', 'prompt', 'sessions.create'] }, request,
    subscribe: () => () => {}, connect: async () => {}, close() {} } as unknown as SessionClient;
  const controller = new TuiSessionController(client);
  const confirm = vi.fn(async () => true);
  const daemon = vi.fn(async () => {});
  const dialogs = { confirm, select: vi.fn(async () => undefined) } as unknown as NavigationDialogs;
  return { confirm, daemon, submit: (input: string) => submitTuiInput(controller, dialogs, input, { cwd: '/fixture', exit() {}, daemon }) };
}

it.each(['/restart', '/daemon restart'])('%s restarts busy work without asking to interrupt it when the daemon holds runs', async input => {
  const f = command(holding);
  expect(await f.submit(input)).toBe(true);
  expect(f.confirm).not.toHaveBeenCalled();
  expect(f.daemon).toHaveBeenCalledExactlyOnceWith(input === '/restart' ? 'relaunch' : 'restart', false);
});

it.each([
  ['/restart', {}],
  ['/daemon stop', holding],
])('%s still confirms interrupting busy work when the restart cannot hold it', async (input, host) => {
  const f = command(host);
  expect(await f.submit(input)).toBe(true);
  expect(f.confirm).toHaveBeenCalledExactlyOnceWith(expect.any(String), '3 active tasks across all sessions will be interrupted. Continue?');
  expect(f.daemon).toHaveBeenCalledExactlyOnceWith(input === '/restart' ? 'relaunch' : 'stop', true);
});

/** `statuses` answers each `host.status` in turn, on top of a ready daemon that holds runs; the first is the read before the hold. */
function application(hold: Record<string, unknown> | Error, statuses: Array<Record<string, unknown>> = []) {
  const identity = { namespaceId: 'production', instanceId: 'old', agentDir: '/agent', rootSet: ['/agent'] };
  const control = vi.fn(async (op: string, mode?: string, _timeoutMs?: number) => {
    if (op === 'host.status') return { outcome: 'accepted', state: 'ready', ...holding, ...statuses.shift() };
    if (mode !== 'hold') return { outcome: 'accepted', state: 'draining' };
    if (hold instanceof Error) throw hold;
    return hold;
  });
  const createClient = vi.fn((_options: SessionClientOptions) => ({ subscribe: () => () => {}, close() {}, connect: async () => ({}), control, identity }) as unknown as SessionClient);
  const waitForStop = vi.fn(async () => {});
  return { control, waitForStop, run: (check: (notices: string[], action: () => Promise<boolean>) => Promise<void>) =>
    runDaemonFelan({ agentDir: '/agent' }, { createClient, waitForStop, runTerminal: async (controller, options) => {
      const notices: string[] = []; controller.subscribe(() => notices.push(controller.notice));
      await check(notices, () => options.onDaemonAction!('restart', false, ''));
    } }) };
}

it('pauses runs at their step end, then drains, before restarting in place', async () => {
  const f = application({ outcome: 'accepted', state: 'draining', held: { action: 'restart', since: 1, until: 2, runs: 2 } });
  await f.run(async (notices, restart) => {
    expect(await restart()).toBe(false);
    expect(notices).toEqual(['Waiting for running steps to finish before restarting…', 'Daemon restarting…', 'Daemon restarted']);
  });
  expect(f.control.mock.calls).toEqual([['host.status'], ['host.restart', 'hold', 190_000], ['host.restart', 'drain']]);
  expect(f.waitForStop).toHaveBeenCalledOnce();
});

it.each(['busy', 'hold_cancelled'])('reports a %s hold without draining, forcing or waiting for a stop', async code => {
  const f = application({ outcome: 'rejected', state: 'ready', error: { code, message: 'A question is waiting for a person.', retryable: true } });
  await f.run(async (_notices, restart) => {
    await expect(restart()).rejects.toThrow('The daemon could not pause its runs for a restart: A question is waiting for a person. '
      + 'Nothing was interrupted. Retry later, or use /restart force to interrupt running work.');
  });
  expect(f.control.mock.calls).toEqual([['host.status'], ['host.restart', 'hold', 190_000]]);
  expect(f.waitForStop).not.toHaveBeenCalled();
});

const dropped = new Error('Control outcome is indeterminate');
const held = { action: 'restart', since: 1, until: 2, runs: 1 };

it('reads the hold from the host status and drains when the daemon drops the socket before answering', async () => {
  const f = application(dropped, [{}, { state: 'draining' }, { state: 'draining', held }]);
  await f.run(async (_notices, restart) => { expect(await restart()).toBe(false); });
  expect(f.control.mock.calls).toEqual([['host.status'], ['host.restart', 'hold', 190_000], ['host.status'], ['host.status'], ['host.restart', 'drain']]);
  expect(f.waitForStop).toHaveBeenCalledOnce();
});

it('reports a hold the daemon ended after dropping the socket, without draining or forcing', async () => {
  const f = application(dropped, [{}, { state: 'draining' }, { state: 'ready' }]);
  await f.run(async (_notices, restart) => {
    await expect(restart()).rejects.toThrow('The daemon could not pause its runs for a restart: The daemon stopped waiting before every run reached the end of its step. '
      + 'Nothing was interrupted. Retry later, or use /restart force to interrupt running work.');
  });
  expect(f.control.mock.calls).toEqual([['host.status'], ['host.restart', 'hold', 190_000], ['host.status'], ['host.status']]);
  expect(f.waitForStop).not.toHaveBeenCalled();
});
