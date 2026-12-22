import type { AgentContext } from '@agentclientprotocol/sdk/unstable';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { parseInteraction, type Interaction, type Presentation, type UiForm, type UiView } from '@felan-ai/session-protocol';
import { readClientSupport } from '../src/acp/client-support.js';
import type { AcpOutbox } from '../src/acp/outbox.js';
import { AcpProtocolInteractions, genericElicitationSchema } from '../src/acp/protocol-interactions.js';
import { AcpProtocolUpdates } from '../src/acp/protocol-updates.js';
import { AcpToolCallIdRegistry } from '../src/acp/session-updates.js';
import type { SessionClient } from '../src/client/client.js';
import { GENERIC_UI_CAPABILITIES } from '../src/client/ui.js';
import { snapshot } from './client-fixtures.js';

const disposals: Array<() => void> = [];
afterEach(() => { for (const dispose of disposals.splice(0)) dispose(); });
const form: UiForm = { title: 'Question', markdown: 'Full context', fallback: 'Answer', input: {
  fields: [{ id: 'value', kind: 'string', label: 'Answer', required: true, maxLength: 100 }], defaults: { value: 'Draft' },
}, actions: [{ id: 'send', label: 'Submit', target: 'element', outcome: 'submit' }, { id: 'cancel', label: 'Cancel', target: 'element', outcome: 'cancel' }] };

function fixture(supportsForms = true, negotiated = true, handlesHostInteractions = () => true) {
  let connection = 'ready'; let revisionState = 'live'; let interactions: Interaction[] = [];
  let presentation: Presentation[] = [];
  const daemonRequest = vi.fn(async () => ({ outcome: 'accepted', result: {} }));
  const request = vi.fn(async (..._args: unknown[]) => ({ action: 'decline', content: {} }));
  const send = vi.fn(); const report = vi.fn();
  const daemon = {
    get status() { return connection; }, capabilities: { operations: ['ui.action'], capabilities: negotiated ? [...GENERIC_UI_CAPABILITIES] : [],
      interactionKinds: ['tool_approval', 'form', 'select', 'confirm', 'input', 'editor', 'ask_user', 'trust', 'dependency'] },
    getInteractions: () => interactions,
    getAttachment: () => ({ state: { status: revisionState, snapshot: { ...snapshot(), presentation } } }), request: daemonRequest,
  } as unknown as SessionClient;
  const handler = new AcpProtocolInteractions(daemon, 'session', { request } as unknown as AgentContext,
    { send, flush: async () => {}, toolId: (id: string) => id, pendingCall: async () => undefined } as unknown as AcpProtocolUpdates, supportsForms, report, handlesHostInteractions);
  disposals.push(() => handler.close());
  return { handler, request, daemonRequest, send, report,
    interactions: (values: Interaction[]) => { interactions = values; },
    form: (definition = form) => { interactions = [parseInteraction({ id: 'question', createdAt: Date.now(), state: 'waiting',
      scope: { kind: 'session', session: 'session', root: 'session' }, request: { kind: 'form', form: definition } })]; },
    elements: (values: Presentation[]) => { presentation = values; },
    connection: (status: string, state = 'live') => { connection = status; revisionState = state; } };
}

describe('ACP generic protocol UI', () => {
  it('shows the command behind an approval that arrives before its call, and falls back to the tool name', async () => {
    const f = fixture();
    const updates = new AcpProtocolUpdates('session', '/workspace', { send: () => {}, flush: async () => {} } as unknown as AcpOutbox,
      new AcpToolCallIdRegistry(), readClientSupport({}));
    const handler = new AcpProtocolInteractions(f.handler.daemon, 'session', { request: f.request } as unknown as AgentContext, updates, false, f.report);
    disposals.push(() => handler.close());
    f.request.mockImplementation(async () => ({ outcome: { outcome: 'selected', optionId: 'reject' } }) as never);
    f.interactions(['call', 'unknown'].map(toolCallId => parseInteraction({ id: `approve-${toolCallId}`, createdAt: Date.now(), state: 'waiting',
      scope: { kind: 'session', session: 'session', root: 'session' },
      request: { kind: 'tool_approval', toolCallId, toolName: 'bash', summary: 'bash\ncommand: rm -rf build', options: [{ id: 'reject', title: 'Reject' }] } })));
    handler.reconcile();
    updates.observe({ ...snapshot(), history: { ...snapshot().history, entries: [{ id: 'message', entryId: 'message', role: 'assistant', timestamp: 1,
      content: [{ type: 'tool_call', id: 'call', name: 'bash', arguments: { command: 'rm -rf build' } }] }] } });
    await vi.waitFor(() => expect(f.request).toHaveBeenCalledTimes(2), { timeout: 10_000 });
    const calls = f.request.mock.calls.map(([, params]) => (params as { toolCall: Record<string, unknown> }).toolCall);
    expect(calls[0]).toMatchObject({ toolCallId: updates.toolId('call'), title: expect.stringContaining('rm -rf build'), kind: 'execute',
      name: 'bash', rawInput: { command: 'rm -rf build' }, status: 'pending' });
    expect(calls[1]).toMatchObject({ toolCallId: updates.toolId('unknown'), title: 'bash', kind: 'other', status: 'pending' });
  });

  it('answers broker-authorized host forms without adding a session scope', async () => {
    const f = fixture();
    f.interactions([parseInteraction({ id: 'host-form', createdAt: Date.now(), state: 'waiting', scope: { kind: 'host' },
      authority: 'local-console',
      request: { kind: 'form', form: { ...form, input: { fields: [] } } } })]);
    f.request.mockResolvedValueOnce({ action: 'accept', content: { choice: 'send' } });
    f.handler.reconcile();
    await vi.waitFor(() => expect(f.daemonRequest).toHaveBeenCalledOnce());
    expect(f.daemonRequest).toHaveBeenCalledWith('interaction.answer', { interactionId: 'host-form',
      answer: { kind: 'form', actionId: 'send', outcome: 'submit', values: {} } }, undefined);
  });

  it.each(['dependency'] as const)('renders negotiated %s host prompts through elicitation', async kind => {
    const f = fixture();
    f.interactions([parseInteraction({ id: 'host-prompt', createdAt: Date.now(), state: 'waiting', scope: { kind: 'host' },
      authority: 'local-console', request: { kind, dependency: 'test-tool', message: 'Install test tool?' } })]);
    f.request.mockResolvedValueOnce({ action: 'accept', content: { value: true } });
    f.handler.reconcile();
    await vi.waitFor(() => expect(f.daemonRequest).toHaveBeenCalledOnce());
    expect(f.daemonRequest).toHaveBeenCalledWith('interaction.answer', { interactionId: 'host-prompt',
      answer: { kind, approved: true } }, undefined);
  });

  it('hands off host presentation without submitting a late result from its previous presenter', async () => {
    let owns = false;
    const f = fixture(true, true, () => owns);
    f.interactions([parseInteraction({ id: 'host-form', createdAt: Date.now(), state: 'waiting', scope: { kind: 'host' },
      request: { kind: 'form', form: { ...form, input: { fields: [] } } } })]);
    let finish!: (value: { action: string; content: Record<string, unknown> }) => void;
    f.request.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    f.handler.reconcile(); expect(f.request).not.toHaveBeenCalled();
    owns = true; f.handler.reconcile();
    await vi.waitFor(() => expect(f.request).toHaveBeenCalledOnce());
    owns = false; f.handler.reconcile();
    expect((f.request.mock.calls[0]?.[2] as { cancellationSignal: AbortSignal }).cancellationSignal.aborted).toBe(true);
    finish({ action: 'accept', content: { choice: 'send' } });
    await Promise.resolve(); expect(f.daemonRequest).not.toHaveBeenCalled();
  });

  it('elicits action choice and genuine typed fields, preserving defaults and canonical answers', async () => {
    const f = fixture(); f.form();
    f.request.mockResolvedValueOnce({ action: 'accept', content: { choice: 'send' } })
      .mockResolvedValueOnce({ action: 'accept', content: { value: 'Typed' } });
    f.handler.reconcile();
    await vi.waitFor(() => expect(f.daemonRequest).toHaveBeenCalledOnce());
    expect(f.request.mock.calls[0]?.[0]).toBe('elicitation/create');
    expect(f.request.mock.calls[0]?.[1]).toMatchObject({ message: expect.stringContaining('Full context') });
    expect(f.request.mock.calls[1]?.[1]).toMatchObject({ requestedSchema: { properties: { value: { type: 'string', default: 'Draft', maxLength: 100 } }, required: ['value'] } });
    expect(f.daemonRequest).toHaveBeenCalledWith('interaction.answer', { interactionId: 'question',
      answer: { kind: 'form', actionId: 'send', outcome: 'submit', values: { value: 'Typed' } } }, { session: 'session' });
  });

  it('handles zero-field forms and explicit cancel without eliciting irrelevant inputs', async () => {
    const f = fixture(); f.form({ ...form, input: { fields: [] } });
    f.request.mockResolvedValueOnce({ action: 'accept', content: { choice: 'send' } });
    f.handler.reconcile(); await vi.waitFor(() => expect(f.daemonRequest).toHaveBeenCalledOnce());
    expect(f.request).toHaveBeenCalledOnce();
    expect(f.daemonRequest.mock.calls[0]).toMatchObject(['interaction.answer', { answer: { values: {}, outcome: 'submit' } }, { session: 'session' }]);
    const cancel = fixture(); cancel.form();
    cancel.request.mockResolvedValueOnce({ action: 'accept', content: { choice: 'cancel' } });
    cancel.handler.reconcile(); await vi.waitFor(() => expect(cancel.daemonRequest).toHaveBeenCalledOnce());
    expect(cancel.request).toHaveBeenCalledOnce();
    expect(cancel.daemonRequest.mock.calls[0]).toMatchObject(['interaction.answer', { answer: { actionId: 'cancel', values: {}, outcome: 'cancel' } }, { session: 'session' }]);
  });

  it('rejects malformed answers and fences stale/disconnected elicitation replies', async () => {
    const malformed = fixture(); malformed.form();
    malformed.request.mockResolvedValueOnce({ action: 'accept', content: { choice: 'send' } }).mockResolvedValueOnce({ action: 'accept', content: {} });
    malformed.handler.reconcile(); await vi.waitFor(() => expect(malformed.report).toHaveBeenCalledOnce());
    expect(malformed.daemonRequest).not.toHaveBeenCalled();
    const f = fixture(); f.form();
    let finish!: (value: { action: string; content: Record<string, unknown> }) => void;
    f.request.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    f.handler.reconcile(); await vi.waitFor(() => expect(f.request).toHaveBeenCalledOnce());
    f.connection('disconnected', 'disconnected'); f.handler.reconcile();
    expect((f.request.mock.calls[0]?.[2] as { cancellationSignal: AbortSignal }).cancellationSignal.aborted).toBe(true);
    finish({ action: 'accept', content: { choice: 'send' } });
    await Promise.resolve(); expect(f.daemonRequest).not.toHaveBeenCalled();
    f.connection('ready'); f.request.mockResolvedValueOnce({ action: 'accept', content: { choice: 'cancel' } });
    f.handler.reconcile(); await vi.waitFor(() => expect(f.daemonRequest).toHaveBeenCalledOnce());
  });

  it('keeps Felan presentation elements out of the ACP conversation', async () => {
    const f = fixture();
    const action = { id: 'run', label: 'Run action', target: 'element' as const, outcome: 'submit' as const };
    f.elements([
      { id: 'status', kind: 'status', key: 'cost', value: { kind: 'text', text: 'Footer' } },
      { id: 'progress', kind: 'progress', revision: 1, label: 'Indexing', state: 'running', actions: [], fallback: 'Indexing' },
      { id: 'document', kind: 'document', revision: 1, title: 'Report', markdown: 'Report', actions: [action], fallback: 'Report' },
      { id: 'view', kind: 'view', revision: 1, title: 'Powerline', fields: [], items: [], actions: [action], fallback: 'Powerline' },
    ]);
    f.form();
    f.request.mockResolvedValueOnce({ action: 'accept', content: { choice: 'cancel' } });
    f.handler.reconcile();
    await vi.waitFor(() => expect(f.daemonRequest).toHaveBeenCalledOnce());
    expect(f.daemonRequest).toHaveBeenCalledWith('interaction.answer', expect.anything(), { session: 'session' });
    expect(f.request).toHaveBeenCalledOnce();
    expect(f.send).not.toHaveBeenCalled(); expect(f.report).not.toHaveBeenCalled();
  });

  it('maps enum identities, multi-selection bounds and zero-field schemas using supported ACP fields', () => {
    expect(genericElicitationSchema({ fields: [] })).toMatchObject({ properties: {}, required: [] });
    expect(genericElicitationSchema({ fields: [{ id: 'many', label: 'Choose', kind: 'multi_select', required: true,
      options: [{ id: 'a', label: 'Same' }, { id: 'b', label: 'Same' }], maxSelections: 1 }], defaults: { many: ['b'] } }))
      .toMatchObject({ properties: { many: { type: 'array', items: { enum: ['a', 'b'] }, maxItems: 1, default: ['b'] } }, required: ['many'] });
  });
});
