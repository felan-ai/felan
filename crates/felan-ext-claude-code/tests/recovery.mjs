import assert from 'node:assert/strict';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { clean, recording, until, user, withCliFixture } from './legacy-cli-fixture.mjs';

await withCliFixture(async ({ dir, bridge, activate, configure }) => {
  const { hooks, provider, model } = activate();
  const { __test } = bridge;
  const cases = [];
  for (const name of ['effort-failure', 'effort-stray', 'effort-timeout', 'changed-tools', 'exit-before-answer', 'idle-failure', 'abort-response', 'stale', 'diverged-history']) {
    const id = `recovery-${name}`;
    const ctx = { cwd: join(dir, name), sessionManager: { getSessionId: () => id }, ui: { notify() {} } };
    await mkdir(ctx.cwd);
    await hooks.session_start({ reason: 'new' }, ctx);
    const { trace, release } = await configure(id, { mode: 'recovery', name });
    const turns = [];
    const context = { messages: [user('first')] };
    for (let i = 0; i < (name === 'abort-response' ? 3 : 2); i++) {
      if (name === 'changed-tools' && i === 1) context.tools = [{ name: 'read', description: 'Read', parameters: { type: 'object', properties: {} } }];
      const opts = { sessionId: id, reasoning: name.startsWith('effort-') && i > 0 ? 'low' : 'high' };
      const abort = name === 'abort-response' && i === 1;
      const controller = new AbortController();
      const stream = provider.streamSimple(model(), context, { ...opts, signal: controller.signal });
      const events = [];
      for await (const { partial, message, error, ...event } of stream) {
        events.push(event);
        if (abort && event.type === 'text_delta') controller.abort();
      }
      const result = clean(await stream.result());
      assert.equal(result.stopReason, abort ? 'aborted' : 'stop', `${name}, turn ${i + 1}: ${result.errorMessage}`);
      turns.push({ context: structuredClone(context), opts, abort, result, events });
      if (i === 0 && (name === 'idle-failure' || name === 'stale')) {
        await release('idle');
        await until(() => !__test.liveQueries.has(id), `${name} retirement`);
      }
      if (name === 'diverged-history' && i === 0) context.messages.push(user('intervening message'));
      context.messages.push({ ...result, timestamp: 0 }, user(`next ${i + 1}`));
    }
    await hooks.session_shutdown({}, ctx);
    const wire = await until(async () => {
      const rows = await trace();
      return rows.some(row => row.closed === 2) && rows;
    }, `${name} replacement exit`);
    assert.equal(wire.filter(row => row.spawn).length, 2, name);
    cases.push({ name, turns, wire });
  }
  await recording('recovery', cases);
});
