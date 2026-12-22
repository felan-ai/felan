import { afterEach, expect, it, vi } from 'vitest';
import { gate } from '../../daemon/test/fixtures/server.js';
import { accepted, waitForDaemonRun } from '../src/acp/daemon-session.js';
import { AcpSessionRegistry } from '../src/acp/session-registry.js';
import { acpDaemonFixture } from './acp-daemon-fixture.js';

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

it('waits for an ACP run across failed automatic reconnect attempts until the restarted daemon returns', async () => {
  const stream = gate();
  const f = await acpDaemonFixture({ onStream: () => stream.promise }); cleanups.push(() => f.dispose());
  cleanups.push(async () => stream.resolve());
  const client = f.createClient({ target: { kind: 'isolated', directory: f.directory, namespaceId: 'unused' }, kind: 'acp', clientVersion: 'fixture', reconnectDelayMs: 20 });
  await client.connect(); accepted(await client.attach(f.root.sessionId));
  const statuses: string[] = []; client.subscribe(() => statuses.push(client.status));
  const { runId } = accepted(await client.request('prompt', { text: 'survive restart' }, { session: f.root.sessionId }));
  const finished = waitForDaemonRun(client, f.root.sessionId, runId);
  await vi.waitFor(() => expect(f.store.session(f.root.sessionId).run.state).toBe('running'));
  f.server.close();
  await vi.waitFor(() => expect(client.reconnection?.attempt).toBeGreaterThanOrEqual(3));
  await f.restartServer();
  await vi.waitFor(() => expect(client.status).toBe('ready'));
  stream.resolve();
  expect((await finished).run.state).toBe('idle');
  expect(statuses.filter(status => status === 'connecting').length).toBeGreaterThanOrEqual(3);
  expect(statuses).not.toContain('blocked');
});

it('holds an ACP prompt sent while the daemon restarts until the session is attached again', async () => {
  const f = await acpDaemonFixture(); cleanups.push(() => f.dispose());
  const registry = new AcpSessionRegistry({ createClient: options => f.createClient({ ...options, reconnectDelayMs: 20 }) }); cleanups.push(() => registry.dispose());
  registry.initialize({});
  const { sessionId } = await registry.newSession({ cwd: f.cwd, mcpServers: [] }, f.editor);
  f.server.close();
  await vi.waitFor(() => expect(f.clients[0]!.status).not.toBe('ready'));
  const prompt = registry.prompt({ sessionId, prompt: [{ type: 'text', text: 'sent during restart' }] }, f.editor);
  await f.restartServer();
  await expect(prompt).resolves.toEqual({ stopReason: 'end_turn' });
  expect(JSON.stringify(f.updates)).toContain('sent during restart');
});
