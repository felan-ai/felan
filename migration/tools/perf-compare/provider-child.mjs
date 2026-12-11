import assert from 'node:assert/strict';
import { join } from 'node:path';
import { serveFixture } from './provider.mjs';

assert(process.connected, 'Expected fixture IPC');
let fixture;
process.on('disconnect', () => fixture?.close());
process.on('message', async ({ op, agent, host, scripts, model }) => {
  try {
    let value;
    if (op === 'start') {
      assert.equal(agent, join(process.env.FELAN_PERF_ROOT, 'rt/agent'));
      assert.equal(process.env.FELAN_AGENT_DIR, agent);
      fixture = await serveFixture(agent, host, scripts);
      value = fixture.port;
    } else if (op === 'read') value = fixture.read(model);
    else if (op === 'verify') fixture.verify();
    else throw new Error(`Unexpected provider operation: ${op}`);
    if (process.connected) process.send({ value });
    else fixture?.close();
  } catch (error) {
    if (process.connected) process.send({ error: error.message });
  }
});
