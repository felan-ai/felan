import assert from 'node:assert/strict';
import { clean, recording, until, user, withCliFixture } from './legacy-cli-fixture.mjs';

await withCliFixture(async ({ dir, activate, configure }) => {
  const { hooks, provider, model } = activate();
  const { trace } = await configure('live', { mode: 'live' });
  const sessionId = 'checked-session';
  const ctx = { cwd: dir, sessionManager: { getSessionId: () => sessionId }, ui: { notify() {} } };
  await hooks.session_start({ reason: 'new' }, ctx);
  const context = { messages: [user('first')], tools: [{ name: 'read', description: 'Read', parameters: { type: 'object', properties: {} } }] };
  const turns = [];
  for (const i of [0, 1, 2]) {
    const opts = { sessionId, reasoning: i < 2 ? 'high' : 'low' };
    const result = clean(await provider.streamSimple(model(), context, opts).result());
    assert.equal(result.stopReason, i === 0 ? 'toolUse' : 'stop', result.errorMessage);
    turns.push({ context: structuredClone(context), opts, result });
    context.messages.push({ ...result, timestamp: 0 });
    if (i === 0) {
      await until(async () => (await trace()).some(row => row.parked), 'two parked MCP calls');
      for (const id of ['alpha', 'beta']) context.messages.push({ role: 'toolResult', toolCallId: id,
        toolName: 'read', isError: false, timestamp: 0, content: [{ type: 'text', text: `answer to ${id}` }],
      });
    } else context.messages.push(user('second'));
  }
  await hooks.session_shutdown({}, ctx);
  const wire = await trace();
  assert.equal(wire.filter(row => row.spawn).length, 1, 'Expected one CLI for a tool continuation and a new prompt');
  assert.deepEqual(wire.find(row => row.results).results.map(row => row.content[0].text), ['answer to beta', 'answer to alpha']);
  assert.deepEqual(wire.find(row => row.control?.subtype === 'apply_flag_settings').control.settings, { effortLevel: 'low' });
  await recording('live', { turns, wire }, turns.length);
});
