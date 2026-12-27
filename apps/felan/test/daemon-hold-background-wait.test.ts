import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { cleanups, harness, session, text, TEST_TIMEOUT_MS } from './fixtures/hold-runs.js';

const WAIT_MS = 30_000;
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

// The felan providers fix the agent directory per process, so this daemon needs its own test file.
it('restarts while a run waits for a background process, and the run learns of its end from the next daemon', async () => {
  const h = await harness([]);
  cleanups.push(() => writeFile(join(h.cwd, 'e-job.go'), '').catch(() => {}));
  let client = await h.connect();
  const e = await session(client, h.cwd, 'ROOT-E start');
  await vi.waitFor(() => expect(h.model.calls.filter(call => call.who === 'root-e')).toHaveLength(2), { timeout: WAIT_MS });

  // The process ends only after the restart, so the ten-minute wait has to end for the hold.
  expect(await h.hold(client)).toMatchObject({ outcome: 'accepted', held: { runs: 1 } });
  await client.close();
  await h.restart();
  client = await h.connect();
  await writeFile(join(h.cwd, 'e-job.go'), '');

  await vi.waitFor(() => {
    expect(h.store().sessionMetadata(e).run).toMatchObject({ state: 'idle' });
    expect(h.model.calls.at(-1)!.context.messages.some(message => text(message).includes('Background process reached terminal status'))).toBe(true);
  }, { timeout: WAIT_MS });
  const results = h.model.calls.at(-1)!.context.messages.filter(message => message.role === 'toolResult').map(text);
  expect(results[1]).toContain('Background process is still running.');
}, TEST_TIMEOUT_MS);
