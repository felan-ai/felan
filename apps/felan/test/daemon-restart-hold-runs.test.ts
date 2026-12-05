import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { afterEach, expect, it, vi } from 'vitest';
import { RUN_CONTINUED_TEXT } from '../../daemon/src/daemon/run-hold.js';
import { requestDaemonRestart } from '../src/client/daemon-stop.js';
import { cleanups, harness, session, text, TEST_TIMEOUT_MS } from './fixtures/hold-runs.js';

const WAIT_MS = 30_000;

afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

it('restarts through the client restart request without interrupting a run in the middle of its step', async () => {
  const h = await harness(['root-b']);
  const client = await h.connect();
  const b = await session(client, h.cwd, 'ROOT-B start');
  await vi.waitFor(async () => expect(await h.log()).toEqual(['root-b']), { timeout: WAIT_MS });
  const run = h.store().sessionMetadata(b).run.id;
  const restarting = requestDaemonRestart(client, false);
  // The hold waits for the gated tool call, so the step is still running when admission closes.
  await vi.waitFor(() => expect(h.state.service.lifecycle.state).toBe('draining'), { timeout: WAIT_MS });
  // Keeps the step running past the daemon's two-second wait for a hello, which a control socket never sends.
  await delay(2_500);
  await writeFile(join(h.cwd, 'root-b.go'), '');
  expect(await restarting).toMatchObject({ outcome: 'accepted' });
  await h.state.service.stopped;
  await client.close();
  await h.start();
  await h.connect();
  await vi.waitFor(() => expect(h.store().sessionMetadata(b).run.state).toBe('idle'), { timeout: WAIT_MS });
  expect(h.store().sessionMetadata(b).run.id).toBe(run);
  expect(await h.log()).toEqual(['root-b']);
  const calls = h.model.calls.filter(call => call.who === 'root-b');
  expect(calls.map(call => call.turn)).toEqual([0, 1]);
  expect(calls[1]!.context.messages.filter(message => text(message) === RUN_CONTINUED_TEXT)).toHaveLength(1);
}, TEST_TIMEOUT_MS);
