import assert from 'node:assert/strict';
import { pkg, recording, until, withCliFixture } from './legacy-cli-fixture.mjs';

await withCliFixture(async ({ bridge: { __test }, configure, toolQuery }) => {
  const { QueryContext } = await import(new URL('dist/bridge/query-state.js', pkg));
  const tools = ['alpha', 'beta', 'gamma'].map(name => ({ name, description: name, parameters: { type: 'object', properties: {} } }));
  const id = n => `toolu_${n}`;
  const call = n => ({ call: { name: tools[n - 1].name, id: id(n) } });
  const reply = n => ({ reply: id(n) });
  const cases = {};
  async function session(name, steps, exercise) {
    const ctx = new QueryContext();
    ctx.turnToolCallIds = [1, 2, 3].map(id);
    const servers = __test.buildMcpServers(tools, ctx);
    const { trace, release } = await configure(name, { mode: 'tool', steps });
    const run = toolQuery(servers);
    void run.catch(() => {});
    const rows = [];
    const snapshot = () => rows.push({ parked: [...ctx.pendingToolCalls.keys()], queued: [...ctx.pendingResults.keys()] });
    const gate = key => until(async () => (await trace()).some(row => row.gate === key), `${name}/${key}`);
    const receive = async n => {
      const row = await until(async () => (await trace()).find(row => row.reply === id(n)), `${name}/${id(n)}`);
      assert(!row.result.error, JSON.stringify(row));
      rows.push(row.result);
    };
    const deliver = (n, isError = false) => __test.deliverToolResults(ctx, [{
      toolCallId: id(n), content: [{ type: 'text', text: `r${n}` }], isError,
    }], null, 4);
    try {
      await exercise({ snapshot, gate, release, receive, deliver, ctx });
      await run;
    } finally {
      ctx.releasePendingToolCalls('Fixture finished');
    }
    cases[name] = rows;
  }

  await session('mixed', [call(1), { wait: 'one-parked' }, reply(1), { wait: 'two-queued' }, call(2), reply(2)],
    async ({ snapshot, gate, release, receive, deliver }) => {
      await gate('one-parked'); snapshot();
      await deliver(1); snapshot(); await release('one-parked'); await receive(1);
      await gate('two-queued'); await deliver(2, true); snapshot();
      await release('two-queued'); await receive(2); snapshot();
    });
  await session('abandoned', [call(1), call(2), { wait: 'parked' }, reply(1), { wait: 'complete' }, reply(2)],
    async ({ snapshot, gate, release, receive, deliver, ctx }) => {
      await gate('parked'); await deliver(1); await release('parked'); await receive(1); snapshot();
      await gate('complete'); await deliver(3); snapshot();
      ctx.releasePendingToolCalls('Query ended'); await release('complete'); await receive(2); snapshot();
    });
  await session('parallel', [call(3), call(1), call(2), { wait: 'all-parked' }, reply(1), reply(2), reply(3)],
    async ({ snapshot, gate, release, receive, deliver }) => {
      await gate('all-parked'); snapshot();
      for (const n of [2, 3, 1]) await deliver(n);
      await release('all-parked');
      for (const n of [1, 2, 3]) await receive(n);
      snapshot();
    });
  await recording('queue', cases, Object.keys(cases).length);
});
