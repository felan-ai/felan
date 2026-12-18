import { randomUUID } from 'node:crypto';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { CURRENT_SESSION_VERSION } from '@felan-ai/agent-core';
import { RegistryExecutions } from '../../src/daemon/executions.js';
import { assistant, fixture, now } from './registry.js';

export async function summaryFixture(count = 1, bytes = 0) {
  const f = await fixture(); const root = randomUUID();
  const timestamp = new Date(now - 1000).toISOString();
  const entries = [{ type: 'message', timestamp, message: { role: 'user', content: 'task' } },
    { type: 'message', timestamp, message: assistant('first') },
    { type: 'message', timestamp, message: { role: 'toolResult', content: [{ type: 'text', text: 'x'.repeat(bytes) + '"role":"assistant"' }] } },
    { type: 'message', timestamp, message: { ...assistant('last'), usage: { ...assistant().usage, input: 3, cacheWrite1h: 2 } } },
    { type: 'message', timestamp: new Date(now + 1000).toISOString(), message: assistant('after completion') }];
  for (let index = -1; index < count; index++) {
    const id = index < 0 ? root : randomUUID(); const piPath = join(f.owner.target.agentDir, `${id}.jsonl`);
    await writeFile(piPath, [JSON.stringify({ type: 'session', id, version: CURRENT_SESSION_VERSION }),
      ...(index < 0 ? [] : entries.map(entry => JSON.stringify(entry)))].join('\n') + '\n');
    f.store.createSession({ id, root, ...(index < 0 ? {} : { parent: root }), cwd: f.cwd, piPath, state: 'open', residency: 'evicted',
      run: { state: 'idle' }, policy: { effective: 'host-default', generation: 0 }, title: '',
      ...(index < 0 ? {} : { execution: { request: { prompt: 'task', description: 'task' }, createdAt: timestamp, startedAt: timestamp,
        completedAt: new Date(now).toISOString(), outcome: 'completed', deliveryId: randomUUID(), completionPending: false } }) });
  }
  const manager = new RegistryExecutions(f.registry, root);
  return { ...f, root, entries, manager, host: manager.host(root), restart: () => new RegistryExecutions(f.createRegistry(), root).host(root),
    cachePath: join(f.owner.target.agentDir, 'execution-summaries.json') };
}
