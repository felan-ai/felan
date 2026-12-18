import { writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import * as daemon from '@felan-ai/daemon/client';
import { DAEMON_VERSION } from '@felan-ai/daemon/version';
import { afterEach, expect, it, vi } from 'vitest';
import { RUN_CONTINUED_TEXT } from '../../daemon/src/daemon/run-hold.js';
import { offlineModel } from '../../daemon/test/fixtures/registry.js';
import { runDaemonFelan } from '../src/client-application.js';
import { SessionClient } from '../src/client/client.js';
import { waitForDaemonStop } from '../src/client/daemon-stop.js';
import { localConnector } from '../src/client/transport.js';
import { resolveInstalledDaemonEntrypoint } from '../src/daemon-entrypoint.js';
import { FELAN_VERSION } from '../src/version.js';
import { cleanups, harness, text, TEST_TIMEOUT_MS } from './fixtures/hold-runs.js';

const WAIT_MS = 30_000;

afterEach(async () => {
  try { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); }
  finally { vi.restoreAllMocks(); }
});

it('reconnects the same attached TUI client with a held run before its old socket reports closure', async () => {
  const h = await harness(['root-b']);
  const initial = await h.connect();
  const resolved = initial.target;
  const target = { kind: 'isolated' as const, directory: dirname(resolved.runtimeDirectory), namespaceId: resolved.namespaceId };
  initial.close();
  const connectLocal = localConnector(resolved);
  let connections = 0;
  let releaseClosed: (() => void) | undefined;
  const client = new SessionClient({ target, clientVersion: FELAN_VERSION, kind: 'tui',
    launch: { entrypoint: resolveInstalledDaemonEntrypoint() }, connector: receiver => {
      const first = ++connections === 1;
      return connectLocal({ frame: receiver.frame, closed: reason => {
        if (first) releaseClosed = () => receiver.closed(reason);
        else receiver.closed(reason);
      } });
    } });
  cleanups.push(async () => client.close());
  await client.connect();
  const identity = client.identity!;
  const launch = vi.spyOn(daemon, 'spawnDetachedDaemon').mockImplementation(async options => {
    expect(options.replacing).toEqual(identity);
    await h.state.service.stopped;
    await h.start();
    return { target, identity: h.state.service.owner.identity, daemonVersion: DAEMON_VERSION };
  });
  const created = await client.request('sessions.create', { cwd: h.cwd, model: { provider: offlineModel.provider, id: offlineModel.id } });
  if (created.outcome !== 'accepted') throw new Error(JSON.stringify(created));
  const sessionId = created.result.sessionId;
  const connect = vi.spyOn(client, 'connect');
  const close = vi.spyOn(client, 'close');
  await runDaemonFelan({ cwd: h.cwd, sessionId }, {
    createClient: () => client,
    waitForStop: async (...args) => {
      await waitForDaemonStop(...args);
      await vi.waitFor(() => expect(releaseClosed).toBeTypeOf('function'), { timeout: WAIT_MS });
      expect(client.status).toBe('ready');
    },
    writeOutput() {},
    runTerminal: async (controller, options) => {
      expect(client.status).toBe('ready');
      await controller.start({ cwd: h.cwd, sessionId });
      expect(connect).toHaveBeenCalledOnce();
      expect(connections).toBe(1);
      expect(await controller.submit('ROOT-B start')).toBe(true);
      await vi.waitFor(async () => expect(await h.log()).toEqual(['root-b']), { timeout: WAIT_MS });
      const run = h.store().sessionMetadata(sessionId).run.id;
      const restarting = options.onDaemonAction!('restart', false, '/daemon restart');
      await vi.waitFor(() => expect(h.state.service.lifecycle.state).toBe('draining'), { timeout: WAIT_MS });
      await writeFile(join(h.cwd, 'root-b.go'), '');
      expect(await restarting).toBe(false);
      expect(connect).toHaveBeenLastCalledWith({ replacing: identity });
      expect(launch).toHaveBeenCalledOnce();
      expect(close).not.toHaveBeenCalled();
      expect(client.identity!.instanceId).not.toBe(identity.instanceId);
      expect(client.status).toBe('ready');
      expect(controller.sessionId).toBe(sessionId);
      expect(controller.state?.status).toBe('live');
      expect(controller.notice).toBe('Daemon restarted');
      releaseClosed!();
      expect(client.status).toBe('ready');
      const replacement = client.identity;
      const connected = connections;
      await controller.reconnect({ replacing: identity });
      expect(client.identity).toEqual(replacement);
      expect(connections).toBe(connected);
      expect(launch).toHaveBeenCalledOnce();
      await vi.waitFor(() => expect(controller.snapshot?.run.state).toBe('idle'), { timeout: WAIT_MS });
      expect(controller.snapshot?.run.id).toBe(run);
      expect(await h.log()).toEqual(['root-b']);
      const calls = h.model.calls.filter(call => call.who === 'root-b');
      expect(calls.map(call => call.turn)).toEqual([0, 1]);
      expect(calls[1]!.context.messages.filter(message => text(message) === RUN_CONTINUED_TEXT)).toHaveLength(1);
    },
  });
}, TEST_TIMEOUT_MS);
