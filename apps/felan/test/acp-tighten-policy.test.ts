import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parseClientEnvelope, type OperationParams } from '@felan-ai/session-protocol';
import { describe, expect, it, vi } from 'vitest';
import { identityFor } from '../../daemon/src/daemon/target.js';
import { gate } from '../../daemon/test/fixtures/server.js';
import { accepted, waitForDaemonRun } from '../src/acp/daemon-session.js';
import { SessionClient } from '../src/client/client.js';
import { localConnector, type ClientTransport } from '../src/client/transport.js';
import { acpDaemonFixture } from './acp-daemon-fixture.js';
import { FakeTransport, delta, snapshot } from './client-fixtures.js';

describe('SessionClient.tightenPolicy', () => {
  it('tightens policy during a live prompt and requests strict policy after reconnecting', async () => {
    const stream = gate();
    const f = await acpDaemonFixture({ onStream: () => stream.promise });
    try {
      const session = f.root.sessionId;
      const dial = localConnector(f.owner.target);
      const attaches: OperationParams<'attach'>[] = [];
      let transport: ClientTransport | undefined;
      const client = f.createClient({ target: { kind: 'isolated', directory: f.directory, namespaceId: f.owner.target.namespaceId },
        clientVersion: 'fixture', kind: 'acp', reconnectAttempts: 0, connector: async receiver => {
          const connection = transport = await dial(receiver);
          return { close: () => connection.close(), send(value) {
            const request = parseClientEnvelope(value);
            if (request.op === 'attach') attaches.push(request.params);
            connection.send(value);
          } };
        } });
      await client.connect();
      const initial = accepted(await client.attach(session));
      expect(initial.snapshot.policy.effective).toBe('host-default');
      const originalId = client.readAttachment(session)!.id;
      const { runId } = accepted(await client.request('prompt', { text: 'keep running' }, { session }));
      await vi.waitFor(() => expect(client.readAttachment(session)?.state.snapshot?.run).toMatchObject({ state: 'running', id: runId }));
      const finished = waitForDaemonRun(client, session, runId);
      void finished.catch(() => {});

      const statuses: Array<string | undefined> = [];
      const unsubscribe = client.subscribe(() => statuses.push(client.readAttachment(session)?.state.status));
      const tightened = accepted(await client.tightenPolicy(session));
      unsubscribe();
      expect(tightened.attachmentId).not.toBe(initial.attachmentId);
      expect(tightened.snapshot.run).toMatchObject({ state: 'running', id: runId });
      expect(tightened.snapshot.policy.effective).toBe('acp-strict');
      expect(f.store.session(session).policy.effective).toBe('acp-strict');
      expect(client.readAttachment(session)).toMatchObject({ id: originalId, binding: tightened.attachmentId, requirePolicy: 'acp-strict' });
      expect(statuses.length).toBeGreaterThan(0);
      expect(statuses.every(status => status === 'live')).toBe(true);

      stream.resolve();
      const completed = await finished;
      expect(completed.run.state).toBe('idle');
      await vi.waitFor(() => expect(client.readAttachment(session)?.state.snapshot?.history.entries)
        .toContainEqual(expect.objectContaining({ role: 'assistant', content: [{ type: 'text', text: 'done' }] })));

      transport!.close();
      await vi.waitFor(() => expect(f.store.session(session).policy.effective).toBe('host-default'));
      await client.connect();
      expect(attaches.map(params => params.requirePolicy)).toEqual([undefined, 'acp-strict', 'acp-strict']);
      expect(client.readAttachment(session)).toMatchObject({ id: originalId, requirePolicy: 'acp-strict',
        state: { status: 'live', snapshot: { policy: { effective: 'acp-strict' } } } });
    } finally { stream.resolve(); await f.dispose(); }
  });

  it('preserves stream suffixes and resets native event sequence at the attach reply', async () => {
    const fake = new FakeTransport();
    const client = new SessionClient({ target: { kind: 'isolated', directory: join(tmpdir(), 'felan-live-refresh'), namespaceId: 'live-refresh' },
      clientVersion: 'fixture', kind: 'acp', capabilities: ['native.events'], connector: fake.connector, reconnectAttempts: 0 });
    const native = (sequence: number, phase: string) => fake.frame({ v: 1, session: 'session', presentationEvent: { sequence, data: { phase } } });
    const observe = vi.fn(); client.subscribePresentation(observe);
    fake.onSend = request => {
      if (request.op === 'hello') fake.reply(request, { attachmentId: 'hello', principal: 'principal', daemonVersion: 'fixture',
        protocol: 1, identity: identityFor(client.target, 'instance'), operations: ['attach'], interactionKinds: [], capabilities: ['native.events'] });
      if (request.op !== 'attach') return;
      if (!request.params.requirePolicy) {
        fake.reply(request, { attachmentId: 'initial', snapshot: snapshot() });
        native(0, 'initial');
        return;
      }
      fake.frame(delta('before'));
      native(1, 'old binding');
      const cut = snapshot(1);
      cut.activeStreams = [{ message: 'message', id: 'assistant', kind: 'assistant', text: 'before', offset: 6 }];
      cut.policy = { effective: 'acp-strict', generation: 1 };
      fake.reply(request, { attachmentId: 'tightened', snapshot: cut });
      fake.frame(delta(' after', 6));
      native(0, 'new binding');
    };
    try {
      await client.connect();
      accepted(await client.attach('session'));
      accepted(await client.tightenPolicy('session'));
      expect(client.readAttachment('session')?.state).toMatchObject({ status: 'live', snapshot: { revision: 1,
        activeStreams: [{ id: 'assistant', text: 'before after' }] } });
      expect(observe.mock.calls.map(([event]) => event.presentationEvent.data.phase)).toEqual(['initial', 'old binding', 'new binding']);
    } finally { client.close(); }
  });
});
