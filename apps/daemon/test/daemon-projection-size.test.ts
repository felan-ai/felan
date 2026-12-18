import { afterEach, expect, it, vi } from 'vitest';
import { fixture, fixtures, supported } from './fixtures/registry.js';

afterEach(async () => { for (const cleanup of fixtures.splice(0)) await cleanup(); });

it.runIf(supported)('serializes each large history message once and reuses its size for snapshots', async () => {
  const f = await fixture(); const b = await f.registry.create({ cwd: f.cwd, target: { kind: 'new' } });
  const projection = f.registry.projection(b.sessionId); const manager = b.runtime.session.sessionManager;
  for (let index = 0; index < 24; index++) manager.appendMessage({ role: 'toolResult', toolCallId: `call-${index}`, toolName: 'read',
    content: [{ type: 'text', text: 'x'.repeat(128 * 1024) }], timestamp: index, isError: false });
  const spy = vi.spyOn(JSON, 'stringify');
  let historyCalls: number; let messageCalls: number; let snapshotHistoryCalls: number;
  try {
    expect(projection.history().entries).toHaveLength(24);
    historyCalls = spy.mock.calls.length;
    messageCalls = spy.mock.calls.filter(([value]) => value && typeof value === 'object' && 'entryId' in value && 'content' in value).length;
    projection.refresh(); spy.mockClear();
    expect(projection.snapshot().history.entries).toHaveLength(24);
    snapshotHistoryCalls = spy.mock.calls.filter(([value]) => value && typeof value === 'object'
      && ('history' in value && value.history?.entries?.length || 'entries' in value && value.entries?.length)).length;
  } finally { spy.mockRestore(); }
  console.log(JSON.stringify({ historyMessages: 24, historyStringifyCalls: historyCalls, messageStringifyCalls: messageCalls, snapshotHistoryStringifyCalls: snapshotHistoryCalls }));
  expect(messageCalls).toBe(24);
  expect(historyCalls).toBe(48);
  expect(snapshotHistoryCalls).toBe(0);
});
