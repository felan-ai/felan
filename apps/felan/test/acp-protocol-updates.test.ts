import type { AgentContext, SessionNotification } from '@agentclientprotocol/sdk/unstable';
import { COMPACTION_MESSAGE_TYPE } from '@felan-ai/ext-session-compaction/view';
import type { Message, Presentation, SessionSnapshot, UiView } from '@felan-ai/session-protocol';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { readClientSupport, type AcpClientSupport } from '../src/acp/client-support.js';
import { AcpOutbox } from '../src/acp/outbox.js';
import { AcpProtocolUpdates } from '../src/acp/protocol-updates.js';
import { AcpToolCallIdRegistry } from '../src/acp/session-updates.js';
import { snapshot } from './client-fixtures.js';

const base = { ...snapshot(), title: '' };
const progress: Presentation = { id: 'compaction:progress', kind: 'status', key: 'compaction:progress',
  value: { kind: 'text', text: 'Compacting context' }, fallback: 'Compacting context' };
const image = { type: 'image', data: 'aW1hZ2U=', mimeType: 'image/png' } as const;
const text = (value: string) => ({ type: 'text' as const, text: value });
const message = (id: string, role: Message['role'], ...content: Message['content']): Message => ({ id, entryId: id, role, content, timestamp: 0 });
const summary = (id: string): Message => ({ ...message(id, 'system', text('Retained context')), customType: COMPACTION_MESSAGE_TYPE });
const withMessages = (...entries: Message[]): SessionSnapshot => ({ ...base, history: { ...base.history, entries } });

function fixture(support: Partial<AcpClientSupport> = {}) {
  const notifications: SessionNotification[] = [];
  const editor = { notify: async (_method: unknown, notification: SessionNotification) => { notifications.push(notification); } } as unknown as AgentContext;
  const outbox = new AcpOutbox(editor, () => true);
  const options = { ...readClientSupport({}), ...support };
  const updates = new AcpProtocolUpdates('session', base.cwd, outbox, new AcpToolCallIdRegistry(), options);
  const updatesSent = () => notifications.map(({ update }) => update);
  return { notifications, outbox, options, updates, updatesSent };
}

afterEach(() => vi.useRealTimers());

describe('ACP transcript updates', () => {
  it('replays user content and assistant chunks with daemon IDs, and retains tool result images', async () => {
    const { updates, updatesSent } = fixture();
    const user = message('user-id', 'user', text('What is this?'), { ...image, name: 'image.png' }, { type: 'resource_link', uri: 'file:///path' });
    const assistant = message('agent-id', 'assistant', { type: 'thinking', text: 'Look at the image' }, text('Checking'),
      { type: 'tool_call', id: 'image-tool', name: 'inspect_image', arguments: {} });
    const result = message('result-id', 'tool', { type: 'tool_result', id: 'image-tool', text: 'Preview', isError: false }, image);
    await updates.replay([user, assistant, result]);
    updates.observe({ ...withMessages(user, assistant, result), tools: [{ id: 'image-tool', name: 'inspect_image', message: assistant.id,
      state: 'completed', output: 'Preview', truncated: false }] });
    await updates.flush();
    expect(updatesSent()).toEqual([
      { sessionUpdate: 'user_message_chunk', messageId: user.id, content: text('What is this?') },
      { sessionUpdate: 'user_message_chunk', messageId: user.id, content: image },
      { sessionUpdate: 'user_message_chunk', messageId: user.id, content: { type: 'resource_link', uri: 'file:///path', name: 'file:///path' } },
      { sessionUpdate: 'agent_thought_chunk', messageId: assistant.id, content: text('Look at the image') },
      { sessionUpdate: 'agent_message_chunk', messageId: assistant.id, content: text('Checking') },
      expect.objectContaining({ sessionUpdate: 'tool_call', toolCallId: 'image-tool', name: 'inspect_image' }),
      { sessionUpdate: 'tool_call_update', toolCallId: 'image-tool', name: 'inspect_image', status: 'completed', content: [
        { type: 'content', content: text('Preview') }, { type: 'content', content: image },
      ] },
    ]);
  });

  it('uses the same daemon message ID in stream deltas and final content without resending prefixes', async () => {
    const { updates, updatesSent } = fixture();
    const user = message('user-id', 'user', image);
    const streaming = { ...withMessages(user), activeStreams: [
      { id: 'reason', message: 'agent-id', kind: 'thinking' as const, text: 'Think', offset: 5 },
      { id: 'output', message: 'agent-id', kind: 'assistant' as const, text: 'Hello', offset: 5 },
    ] };
    updates.observe(streaming);
    updates.observe(streaming);
    const assistant = message('agent-id', 'assistant', { type: 'thinking', text: 'Thinking' }, text('Hello!'),
      { type: 'tool_call', id: 'tool', name: 'do_work', arguments: {} });
    const running = { ...withMessages(user, assistant), tools: [{ id: 'tool', name: 'do_work', message: assistant.id,
      state: 'running' as const, output: 'pending', truncated: false }] };
    updates.observe(running);
    updates.observe(running);
    await updates.flush();
    expect(updatesSent()).toEqual([
      { sessionUpdate: 'user_message_chunk', messageId: user.id, content: image },
      { sessionUpdate: 'agent_thought_chunk', messageId: assistant.id, content: text('Think') },
      { sessionUpdate: 'agent_message_chunk', messageId: assistant.id, content: text('Hello') },
      { sessionUpdate: 'agent_thought_chunk', messageId: assistant.id, content: text('ing') },
      { sessionUpdate: 'agent_message_chunk', messageId: assistant.id, content: text('!') },
      expect.objectContaining({ sessionUpdate: 'tool_call', toolCallId: 'tool', name: 'do_work' }),
      expect.objectContaining({ sessionUpdate: 'tool_call_update', toolCallId: 'tool', name: 'do_work', status: 'in_progress' }),
    ]);
  });
});

function powerline(tokens: number | null, contextWindow: number, cost: number): UiView {
  return { id: 'powerline', kind: 'view', revision: 1, title: 'Powerline', hint: { id: 'felan.powerline', version: '3.0.0' },
    fields: ['segment', 'data', 'color'].map(id => ({ id, label: id, valueKind: 'text' })),
    items: [
      { id: 'context', values: { segment: 'context', color: 'context', data: JSON.stringify({ tokens, contextWindow, percent: null }) }, fallback: 'Context' },
      { id: 'session', values: { segment: 'session', color: 'session', data: JSON.stringify({ input: 0, output: 0, cacheRead: 0, cacheWrite: 0, cost }) }, fallback: 'Session' },
    ], actions: [], fallback: 'Powerline data' };
}

describe('ACP usage updates', () => {
  it('emits only valid changed usage without requiring a client capability', async () => {
    const { updates, updatesSent } = fixture();
    const observe = (view: UiView) => updates.observe({ ...base, presentation: [view] });
    const initial = powerline(7, 100, 0);
    updates.observe(base);
    observe(initial);
    observe(initial);
    observe(powerline(8, 100, 0));
    await updates.flush();
    observe(powerline(8, 100, 0));
    observe(powerline(8, 200, 0));
    observe(powerline(8, 200, 0.1));
    observe(powerline(null, 300, 0.2));
    observe(powerline(7, 0, 0.2));
    observe(powerline(7, 100, -1));
    observe({ ...initial, items: initial.items.slice(0, 1) });
    const invalid = { ...initial, items: [{ ...initial.items[0]!, values: { ...initial.items[0]!.values, data: '{' } }] };
    updates.observe({ ...withMessages(message('user-id', 'user', text('Still delivered'))), presentation: [invalid] });
    observe(powerline(8, 200, 0.1));
    await updates.flush();
    expect(updatesSent()).toEqual([
      { sessionUpdate: 'usage_update', used: 7, size: 100, cost: { amount: 0, currency: 'USD' } },
      { sessionUpdate: 'usage_update', used: 8, size: 100, cost: { amount: 0, currency: 'USD' } },
      { sessionUpdate: 'usage_update', used: 8, size: 200, cost: { amount: 0, currency: 'USD' } },
      { sessionUpdate: 'usage_update', used: 8, size: 200, cost: { amount: 0.1, currency: 'USD' } },
      { sessionUpdate: 'user_message_chunk', messageId: 'user-id', content: text('Still delivered') },
    ]);
  });
});

describe('ACP compaction updates', () => {
  it('replays each compaction once in transcript order and ignores progress when unsupported', async () => {
    const transcript = [message('before', 'user', text('Before')), summary('summary'), message('after', 'assistant', text('After')), summary('second')];
    const enabled = fixture({ compaction: true });
    await enabled.updates.replay(transcript);
    await enabled.updates.replay(transcript);
    expect(enabled.updatesSent()).toEqual([
      { sessionUpdate: 'user_message_chunk', messageId: 'before', content: text('Before') },
      { sessionUpdate: 'compaction_update', compactionId: 'summary', status: 'completed', summary: [text('Retained context')] },
      { sessionUpdate: 'agent_message_chunk', messageId: 'after', content: text('After') },
      { sessionUpdate: 'compaction_update', compactionId: 'second', status: 'completed', summary: [text('Retained context')] },
    ]);
    const disabled = fixture();
    await disabled.updates.replay(transcript);
    disabled.updates.observe({ ...base, presentation: [progress] });
    disabled.updates.observe(withMessages({ ...summary('live-summary'), role: 'assistant' }));
    await disabled.updates.flush();
    expect(disabled.updatesSent()).toEqual(enabled.updatesSent().filter(update => update.sessionUpdate !== 'compaction_update'));
  });

  it.each([true, false])('closes the live compaction with its original ID when progress is removed first: %s', async removedFirst => {
    vi.useFakeTimers();
    const { updates, updatesSent } = fixture({ compaction: true });
    const start = { ...base, presentation: [progress] };
    updates.observe(start);
    updates.observe(start);
    const completed = withMessages(summary('summary'));
    if (removedFirst) updates.observe(base);
    else {
      updates.observe({ ...completed, presentation: [progress] });
      updates.observe({ ...completed, presentation: [progress] });
    }
    updates.observe(completed);
    await vi.runOnlyPendingTimersAsync();
    await updates.flush();
    const first = updatesSent()[0];
    expect(first).toMatchObject({ sessionUpdate: 'compaction_update', status: 'in_progress' });
    if (first?.sessionUpdate !== 'compaction_update') throw new Error('Expected progress');
    expect(first.compactionId).not.toBe('summary');
    expect(updatesSent()).toEqual([first, { sessionUpdate: 'compaction_update', compactionId: first.compactionId,
      status: 'completed', summary: [text('Retained context')] }]);
  });

  it('ends an unresolved compaction as failed or cancelled and uses a fresh ID next time', async () => {
    vi.useFakeTimers();
    const { updates, updatesSent } = fixture({ compaction: true });
    const start = { ...base, presentation: [progress] };
    updates.observe(start);
    updates.observe(base);
    await vi.runOnlyPendingTimersAsync();
    updates.observe(start);
    updates.observe({ ...start, run: { state: 'cancelling' } });
    updates.observe(base);
    updates.observe(base);
    await vi.runOnlyPendingTimersAsync();
    await updates.flush();
    const values = updatesSent().filter(update => update.sessionUpdate === 'compaction_update');
    expect(values.map(update => update.status)).toEqual(['in_progress', 'failed', 'in_progress', 'cancelled']);
    expect(values[0]!.compactionId).toBe(values[1]!.compactionId);
    expect(values[2]!.compactionId).toBe(values[3]!.compactionId);
    expect(values[0]!.compactionId).not.toBe(values[2]!.compactionId);
  });
});

describe('ACP notices', () => {
  it.each([true, false])('uses the first snapshot as a baseline and respects support: %s', async notices => {
    const { updates, updatesSent } = fixture({ notices });
    const notify = (level: 'info' | 'warning' | 'error', text: string) => updates.observe({ ...base,
      presentation: [{ id: 'notice', kind: 'notification', level, text }] });
    await updates.replay([]);
    notify('info', 'Title\r\nDescription');
    notify('info', 'Title\r\nDescription');
    await updates.flush();
    expect(updatesSent()).toEqual([]);
    notify('info', 'Title\r\nNew description');
    notify('warning', 'Title\r\nNew description');
    notify('warning', 'Title\r\nNew description');
    updates.observe(base);
    notify('error', '\nBody only');
    await updates.flush();
    expect(updatesSent()).toEqual(notices ? [
      { sessionUpdate: 'notice', severity: 'info', title: 'Title', description: 'New description' },
      { sessionUpdate: 'notice', severity: 'warning', title: 'Title', description: 'New description' },
      { sessionUpdate: 'notice', severity: 'error', title: 'Notification', description: 'Body only' },
    ] : []);
  });
});

describe('ACP task plan integration', () => {
  it('folds absorbed history without replaying and keeps open tool calls for later results', async () => {
    const { updates, updatesSent } = fixture({ plan: true });
    const history = [message('user', 'user', text('Prior message')),
      message('create-request', 'assistant', { type: 'tool_call', id: 'create', name: 'TaskCreate', arguments: {} }),
      message('create-result', 'tool', { type: 'tool_result', id: 'create', text: 'Created', isError: false,
        details: { revision: 1, task: { id: 'T-ABC123', title: 'Review changes', priority: 2, status: 'pending', createdAt: '2025-01-01T10:00:00.000Z' } } }),
      message('read-request', 'assistant', { type: 'tool_call', id: 'read-doc', name: 'read', arguments: { path: 'example.md' } })];
    updates.absorbHistory(history);
    await updates.flush();
    expect(updatesSent()).toEqual([]);
    updates.observe(withMessages(...history));
    const live = withMessages(...history, message('read-result', 'tool', { type: 'tool_result', id: 'read-doc', text: 'Contents', isError: false }));
    updates.observe(live);
    updates.observe(live);
    await updates.flush();
    expect(updatesSent()).toEqual([
      { sessionUpdate: 'plan_update', plan: { type: 'items', planId: 'tasks', entries: [{ content: 'Review changes', priority: 'medium', status: 'pending' }] } },
      { sessionUpdate: 'tool_call_update', toolCallId: 'read-doc', name: 'read', status: 'completed', content: [{ type: 'content', content: text('Contents') }] },
    ]);
  });

  it('sends one plan after replay and publishes child changes on the root session', async () => {
    const root = fixture({ plan: true });
    const child = new AcpProtocolUpdates('child', base.cwd, root.outbox, new AcpToolCallIdRegistry(), root.options, root.updates.plan);
    function taskMessages(id: string, name: string, revision: number, status: string): Message[] {
      return [message(`${id}-request`, 'assistant', { type: 'tool_call', id, name, arguments: {} }),
        message(`${id}-result`, 'tool', { type: 'tool_result', id, text: status, isError: false,
          details: { revision, task: { id: 'T-ABC123', title: 'Review changes', priority: 2, status, createdAt: '2025-01-01T10:00:00.000Z' } } })];
    }
    const history = [...taskMessages('create', 'TaskCreate', 1, 'pending'), ...taskMessages('claim', 'TaskUpdate', 2, 'in_progress')];
    await root.updates.replay(history);
    const plans = () => root.notifications.filter(({ update }) => update.sessionUpdate === 'plan_update');
    const plan = (status: string) => ({ sessionId: 'session', update: { sessionUpdate: 'plan_update',
      plan: { type: 'items', planId: 'tasks', entries: [{ content: 'Review changes', priority: 'medium', status }] } } });
    expect(plans()).toEqual([plan('in_progress')]);
    expect(root.notifications.at(-1)).toEqual(plan('in_progress'));
    root.updates.observe(withMessages(...history));
    const result = taskMessages('complete', 'TaskUpdate', 3, 'completed');
    child.observe(withMessages(...result));
    child.observe(withMessages(...result));
    await child.flush();
    expect(plans()).toEqual([plan('in_progress'), plan('completed')]);
    expect(root.notifications).toContainEqual({ sessionId: 'child', update: { sessionUpdate: 'tool_call_update', toolCallId: 'complete',
      name: 'TaskUpdate', status: 'completed', content: [{ type: 'content', content: text('completed') }] } });
  });
});
