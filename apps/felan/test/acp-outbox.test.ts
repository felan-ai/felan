import { methods, type AgentContext, type SessionUpdate } from '@agentclientprotocol/sdk/unstable';
import { describe, expect, it, vi } from 'vitest';
import { AcpOutbox } from '../src/acp/outbox.js';

function update(text: string): SessionUpdate { return { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text } }; }

describe('AcpOutbox', () => {
  it('waits for delivery and preserves order across session IDs', async () => {
    const first = Promise.withResolvers<void>();
    const notify = vi.fn<AgentContext['notify']>().mockResolvedValue(undefined).mockReturnValueOnce(first.promise);
    const outbox = new AcpOutbox({ notify } as unknown as AgentContext, () => true);
    const flushed = vi.fn();
    outbox.send('root', update('first'));
    outbox.send('child', update('second'));
    outbox.send('root', update('third'));
    const flush = outbox.flush().then(flushed);
    await Promise.resolve();
    expect(notify.mock.calls).toEqual([[methods.client.session.update, { sessionId: 'root', update: update('first') }]]);
    expect(flushed).not.toHaveBeenCalled();
    first.resolve();
    await flush;
    expect(notify.mock.calls.slice(1)).toEqual([
      [methods.client.session.update, { sessionId: 'child', update: update('second') }],
      [methods.client.session.update, { sessionId: 'root', update: update('third') }],
    ]);
  });

  it('drops updates sent while inactive and updates still queued when it becomes inactive', async () => {
    const notify = vi.fn<AgentContext['notify']>().mockResolvedValue(undefined);
    let active = false;
    const outbox = new AcpOutbox({ notify } as unknown as AgentContext, () => active);
    outbox.send('root', update('inactive when sent'));
    active = true;
    await outbox.flush();
    outbox.send('child', update('inactive when delivered'));
    active = false;
    await outbox.flush();
    expect(notify).not.toHaveBeenCalled();
  });

  it.each([{ error: new Error('delivery failed') }, { error: undefined }])('retains the first delivery failure ($error)', async ({ error }) => {
    const notify = vi.fn<AgentContext['notify']>().mockRejectedValueOnce(error).mockRejectedValueOnce(new Error('later failure'));
    const outbox = new AcpOutbox({ notify } as unknown as AgentContext, () => true);
    outbox.send('root', update('first'));
    outbox.send('child', update('second'));
    await expect(outbox.flush()).rejects.toBe(error);
    outbox.send('root', update('third'));
    await expect(outbox.flush()).rejects.toBe(error);
    expect(notify).toHaveBeenCalledOnce();
  });
});
