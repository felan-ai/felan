import { WORKSPACE_LIMITS, type WorkspaceResult } from '@felan-ai/session-protocol';
import { expect, it, vi } from 'vitest';
import { SessionFanout, type FanoutSink } from '../src/daemon/fanout.js';
import { WorkspaceSocketChannel } from '../src/daemon/workspace-socket.js';
import { WorkspaceService, type WorkspaceSubscription } from '../src/workspace/index.js';

it('bounds held socket responses and drops them when a viewer never acknowledges and keeps requesting data', async () => {
  const service = new WorkspaceService({ lookup: async () => undefined });
  const result: WorkspaceResult<'files.read'> = { kind: 'text', language: 'plaintext', content: 'x'.repeat(WORKSPACE_LIMITS.messageBytes * 3 / 4) };
  const subscription = { call: vi.fn<WorkspaceSubscription['call']>().mockResolvedValue(result), close: vi.fn() };
  vi.spyOn(service, 'subscribe').mockReturnValue(subscription);
  let sent = 0;
  const write = vi.fn<FanoutSink['write']>((data, done) => { sent += data.byteLength; done(); return true; });
  const close = vi.fn(() => channel.close());
  const budget = WORKSPACE_LIMITS.messageBytes;
  const out = new SessionFanout({ write, close }, { bytes: budget, frames: 1024 });
  const channel = new WorkspaceSocketChannel('channel', out, service, 'session');
  const read = (index: number) => channel.call({ type: 'request', id: `read-${index}`, method: 'files.read', params: { path: 'file.txt' } });
  const flush = () => new Promise<void>(resolve => setImmediate(resolve));
  try {
    for (let index = 1; index <= 2; index++) { await read(index); await flush(); }
    expect(write).toHaveBeenCalledTimes(2);
    expect(sent).toBeGreaterThan(WORKSPACE_LIMITS.messageBytes);
    expect(sent).toBeLessThanOrEqual(WORKSPACE_LIMITS.unacknowledgedBytes);
    expect(out.pendingBytes).toBe(0);

    await read(3); await flush();
    expect(write).toHaveBeenCalledTimes(2);
    expect(out.pendingFrames).toBe(1);
    expect(out.pendingBytes).toBeGreaterThan(budget / 2);
    expect(out.pendingBytes).toBeLessThanOrEqual(budget);

    await read(4); await flush();
    expect(close).toHaveBeenCalledExactlyOnceWith('resync_required');
    expect(subscription.close).toHaveBeenCalledOnce();
    expect(write).toHaveBeenCalledTimes(2);
    expect(out.closed).toBe(true);
    expect(out.pendingFrames).toBe(0);
    expect(out.pendingBytes).toBe(0);
  } finally { out.close('closed'); service.close(); }
});
