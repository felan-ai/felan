import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { SessionRegistry } from '../../daemon/src/daemon/registry.js';
import { cleanups, harness, session, text, TEST_TIMEOUT_MS } from './fixtures/hold-runs.js';

const WAIT_MS = 30_000;
const NOTICE = 'Background process reached terminal status';
afterEach(async () => { vi.restoreAllMocks(); for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

// The felan providers fix the agent directory per process, so this daemon needs its own test file.
it('keeps held runs running when a background command\'s finish notice starts their next turn while their sessions open', async () => {
  const h = await harness(['root-c', 'child-d']);
  const finishJobs = () => Promise.all(['c-job', 'd-job'].map(name => writeFile(join(h.cwd, `${name}.go`), '').catch(() => {})));
  cleanups.push(async () => { await finishJobs(); });
  let client = await h.connect();
  const c = await session(client, h.cwd, 'ROOT-C start'); const d = await session(client, h.cwd, 'ROOT-D start');
  await vi.waitFor(async () => expect(await h.log()).toEqual(['child-d', 'root-c']), { timeout: WAIT_MS });
  await vi.waitFor(() => expect(h.store().sessionMetadata(d).run.state).toBe('idle'), { timeout: WAIT_MS });
  const child = h.store().sessionMetadatas().find(row => row.parent === d)!.id;
  expect(await client.request('steer', { text: 'STEER-C' }, { session: c })).toMatchObject({ outcome: 'accepted' });
  const runs = Object.fromEntries([c, child].map(id => [id, h.store().sessionMetadata(id).run.id]));
  expect(await h.hold(client)).toMatchObject({ outcome: 'accepted', held: { runs: 2 } });
  await client.close();
  await h.stop();

  // The commands finish between the daemons, and each session opens slowly enough for its notice to reach the model first.
  await finishJobs();
  let answer!: () => void;
  h.model.script.answering = new Promise<void>(resolve => { answer = resolve; });
  cleanups.push(async () => answer());
  const noticed = (who: string) => h.model.calls.some(call => call.who === who && call.context.messages.some(message => text(message).includes(NOTICE)));
  const restore = SessionRegistry.prototype.restore;
  vi.spyOn(SessionRegistry.prototype, 'restore').mockImplementation(async function (this: SessionRegistry, id, context) {
    const binding = await restore.call(this, id, context);
    if (id === c || id === child) await vi.waitFor(() => expect(noticed(id === c ? 'root-c' : 'child-d')).toBe(true), { timeout: WAIT_MS });
    return binding;
  });
  await h.start();
  client = await h.connect();
  await vi.waitFor(() => expect(h.state.service.registry.restoring).toBe(false), { timeout: WAIT_MS });

  // Their model requests are still open, so clients must see both runs as running, under the IDs they were held with.
  for (const id of [c, child]) expect(h.store().sessionMetadata(id).run).toMatchObject({ id: runs[id], state: 'running' });
  expect(h.store().sessionMetadata(child).execution).not.toHaveProperty('completedAt');

  answer();
  await vi.waitFor(() => { for (const id of [c, child]) expect(h.store().sessionMetadata(id).run).toMatchObject({ id: runs[id], state: 'idle' }); }, { timeout: WAIT_MS });
  await vi.waitFor(() => expect(h.store().sessionMetadata(child).execution).toMatchObject({ outcome: 'completed' }), { timeout: WAIT_MS });
  // The message queued before the restart still reaches the model, and nothing ran or was delivered twice.
  const calls = h.model.calls.filter(call => call.who === 'root-c');
  const said = (value: string) => calls.at(-1)!.context.messages.filter(message => text(message).includes(value)).length;
  expect([said('STEER-C'), said(NOTICE)]).toEqual([1, 1]);
  expect(await h.log()).toEqual(['child-d', 'root-c']);
  await client.attach(c);
  expect(await client.request('prompt', { text: 'next' }, { session: c })).toMatchObject({ outcome: 'accepted' });
}, TEST_TIMEOUT_MS);
