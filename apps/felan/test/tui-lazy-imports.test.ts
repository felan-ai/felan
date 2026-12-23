import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, it, vi } from 'vitest';
import type { SessionClient } from '../src/client/client.js';
import { snapshot } from './client-fixtures.js';

vi.mock('@felan-ai/agent-core', () => {
  throw new Error('The terminal frontend must not initialize the agent runtime.');
});
vi.mock('@felan-ai/daemon', () => {
  throw new Error('The terminal frontend must not load the daemon barrel.');
});
vi.mock('@felan-ai/daemon/daemon-bootstrap', () => {
  throw new Error('The terminal frontend must not load the daemon bootstrap.');
});
const supabase = vi.hoisted(() => ({ load: vi.fn() }));
vi.mock('@supabase/supabase-js', () => {
  supabase.load();
  throw new Error('Only opening a stored session may import Supabase.');
});

it('loads version and host configuration from public subpaths without the daemon runtime', async () => {
  const { DAEMON_VERSION } = await import('@felan-ai/daemon/version');
  const { loadHostConfig, resolveHostComposition } = await import('@felan-ai/daemon/host-config');
  expect(DAEMON_VERSION).toMatch(/^\d+\.\d+\.\d+/u);
  expect(loadHostConfig).toBeTypeOf('function');
  expect(resolveHostComposition).toBeTypeOf('function');
});

it('loads the terminal frontend without evaluating the agent runtime', async () => {
  const { runDaemonTerminal } = await import('../src/tui/run.js');
  expect(runDaemonTerminal).toBeTypeOf('function');
  expect(supabase.load).not.toHaveBeenCalled();
});

it('opens a local session without reading the account or exchanging a database token', async () => {
  const { runDaemonFelan } = await import('../src/client-application.js');
  const { FelanAccount } = await import('../src/client/account/index.js');
  const fetch = vi.fn(async () => { throw new Error('Unexpected request'); });
  const account = new FelanAccount({ agentDir: '/unused', client: { kind: 'tui', version: 'fixture' }, fetch });
  const current = vi.spyOn(account, 'current').mockRejectedValue(new Error('Unexpected account check'));
  const model = snapshot();
  const client = {
    status: 'ready', connect: vi.fn(), subscribe: () => () => {}, close() {},
    attach: vi.fn(async () => ({ outcome: 'accepted', result: { snapshot: model } })),
    readAttachment: () => ({ state: { status: 'live', snapshot: model } }),
    detach: vi.fn(), request: vi.fn(),
  };
  await runDaemonFelan({ agentDir: '/unused', sessionId: model.session }, {
    account, createClient: () => client as unknown as SessionClient,
    runTerminal: async (controller, options) => {
      expect(options.account).toBe(account);
      await controller.start(options);
      expect(controller.snapshot).toBe(model);
    },
  });
  expect(client.request).not.toHaveBeenCalled();
  expect(current).not.toHaveBeenCalled();
  expect(fetch).not.toHaveBeenCalled();
  expect(supabase.load).not.toHaveBeenCalled();
});

it('resolves client identity and host composition without loading the daemon server', async () => {
  const root = await mkdtemp(join(tmpdir(), 'felan-lazy-client-'));
  try {
    const { clientDaemonTarget, runDaemonFelan } = await import('../src/client-application.js');
    const { resolveClientHostComposition } = await import('../src/daemon-entrypoint.js');
    const signal = AbortSignal.abort();
    await runDaemonFelan({ daemonRuntime: root, signal });
    const composition = await resolveClientHostComposition(clientDaemonTarget({ daemonRuntime: root }));
    expect(composition.managerPackage).toBe('@felan-ai/felan');
    expect(composition.configDigest).toMatch(/^[a-f0-9]{64}$/u);
  } finally { await rm(root, { recursive: true, force: true }); }
});
