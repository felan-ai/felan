import { describe, expect, it } from 'vitest';
import { LIMITS, type KnownSessionChange, type SessionSnapshot, type TextStreamEvent } from '@felan-ai/session-protocol';
import { applySessionChange, applySessionText, completionOnly } from '../src/index.js';

function snapshot(revision = 0): SessionSnapshot {
  return { session: 'session', root: 'session', revision, cwd: '/fixture', title: 'fixture', state: 'open', residency: 'warm',
    branch: 'branch', history: { revision, branch: 'branch', entries: [] }, model: { provider: 'fixture', id: 'fixture' }, thinking: 'off',
    queue: [], run: { state: 'idle' }, catalog: { tools: [], commands: [], models: [] }, policy: { effective: 'host-default', generation: 0 },
    interactions: [], children: [], processes: [], tools: [], presentation: [], activeStreams: [], completionOnlyStreams: [] };
}

function delta(text: string, offset = 0, kind: 'assistant' | 'thinking' = 'assistant', message = 'message'): TextStreamEvent {
  return { v: 1, session: 'session', stream: { id: kind, message, kind, offset }, text };
}

const message: SessionSnapshot['history']['entries'][number] = {
  id: 'message', entryId: 'entry', role: 'assistant', timestamp: 1, content: [{ type: 'text', text: 'Finished' }],
};
const active = { ...delta('A').stream, text: 'A', offset: 1 };
const waiting = { id: 'thinking', message: 'message', kind: 'thinking', reason: 'lost' } as const;
const document = { id: 'document', kind: 'document' as const, revision: 3, title: 'Document', markdown: 'Content', fallback: 'Document', actions: [] };

describe('applySessionChange', () => {
  const tool = { id: 'tool', name: 'read', message: 'message', state: 'completed', output: 'text', truncated: false } as const;
  const run = { state: 'running', id: 'run' } as const;
  const queue = [{ id: 'pending', kind: 'steer', prompt: { text: 'Continue' }, origin: { kind: 'automation', source: 'fixture' } }] satisfies SessionSnapshot['queue'];
  const interaction = { id: 'interaction', scope: { kind: 'session', session: 'session', root: 'session' },
    request: { kind: 'confirm', title: 'Continue?', message: 'Confirm' }, createdAt: 1, state: 'waiting' } as const;
  const model = { provider: 'fixture', id: 'other' };
  const policy = { effective: 'acp-strict', generation: 1 } as const;
  const generation = 'a'.repeat(64);
  const child = { session: 'child', parent: 'session', root: 'session', title: 'Child', state: 'open', run } as const;
  const process = { id: 'process', session: 'session', root: 'session', kind: 'foreground', state: 'exited', command: 'print',
    cwd: '/old-checkout', startedAt: 1, controllable: false, outputOffset: 0 } as const;
  const otherProcess = { ...process, id: 'other' };
  const catalog = { tools: [], commands: [], models: [], cursor: 'next' };
  const nextDocument = { ...document, revision: 4 };
  const limited = { id: active.id, kind: active.kind, message: active.message, reason: 'limit' } as const;

  const revision = 2;
  const cases = {
    'message.completed': [{ type: 'message.completed', message }, {
      history: { revision, branch: 'branch', entries: [message] }, activeStreams: [], completionOnlyStreams: [],
    }],
    'tool.updated': [{ type: 'tool.updated', tool }, { tools: [tool] }],
    'run.updated': [{ type: 'run.updated', run }, { run }],
    'queue.updated': [{ type: 'queue.updated', queue }, { queue }],
    'interaction.requested': [{ type: 'interaction.requested', interaction: { ...interaction, expiresAt: 3 } },
      { interactions: [{ ...interaction, expiresAt: 3 }] }],
    'interaction.resolved': [{ type: 'interaction.resolved', interaction: { ...interaction, state: 'cancelled', resolvedAt: 2,
      result: { cancelled: true, reason: 'user' } } }, { interactions: [] }],
    'metadata.updated': [{ type: 'metadata.updated', title: 'New title', state: 'closed', residency: 'evicted' },
      { title: 'New title', state: 'closed', residency: 'evicted' }],
    'cwd.updated': [{ type: 'cwd.updated', cwd: '/fixture', pendingCwd: '/fixture/worktree' }, { cwd: '/fixture', pendingCwd: '/fixture/worktree' }],
    'model.updated': [{ type: 'model.updated', model, thinking: 'high' }, { model, thinking: 'high' }],
    'branch.updated': [{ type: 'branch.updated', branch: 'new-branch', history: { revision: 5, branch: 'new-branch', entries: [message] } },
      { branch: 'new-branch', history: { revision, branch: 'new-branch', entries: [message] }, activeStreams: [], completionOnlyStreams: [] }],
    'policy.updated': [{ type: 'policy.updated', policy }, { policy }],
    'executions.changed': [{ type: 'executions.changed', generation }, { executionsGeneration: generation }],
    'child.updated': [{ type: 'child.updated', child }, { children: [child] }],
    'process.updated': [{ type: 'process.updated', process }, { processes: [otherProcess, process] }],
    'tasks.updated': [{ type: 'tasks.updated' }, {}],
    'presentation.updated': [{ type: 'presentation.updated', presentation: nextDocument }, { presentation: [nextDocument] }],
    'presentation.removed': [{ type: 'presentation.removed', id: document.id }, { presentation: [] }],
    'catalog.updated': [{ type: 'catalog.updated', catalog }, { catalog }],
    'stream.completion_only': [{ type: 'stream.completion_only', stream: limited }, { activeStreams: [], completionOnlyStreams: [waiting, limited] }],
  } satisfies { [Type in KnownSessionChange['type']]: [Extract<KnownSessionChange, { type: Type }>, Partial<SessionSnapshot>] };

  it.each(Object.entries(cases))('applies %s at the supplied revision without ordering or mutating the input', (_type, [change, expected]) => {
    const before: SessionSnapshot = { ...snapshot(10), interactions: [interaction],
      processes: [{ ...process, state: 'running' }, otherProcess], presentation: [document], activeStreams: [active], completionOnlyStreams: [waiting] };
    const original = structuredClone(before);
    expect(applySessionChange(before, change, revision)).toEqual({ type: 'applied',
      snapshot: { ...original, revision, history: { ...original.history, revision }, ...expected } });
    expect(before).toEqual(original);
  });

  it.each([['cancelled', '/fixture'], ['moved', '/fixture/worktree']])('clears pendingCwd when a move is %s', (_state, cwd) => {
    const before = { ...snapshot(1), pendingCwd: '/fixture/worktree', processes: [process] };
    expect(applySessionChange(before, { type: 'cwd.updated', cwd }, revision)).toStrictEqual({ type: 'applied',
      snapshot: { ...snapshot(revision), cwd, processes: [process] } });
    expect(before.pendingCwd).toBe('/fixture/worktree');
  });

  it.each([document, { ...document, revision: 2 }, { id: document.id, kind: 'status' as const, key: 'status',
    value: { kind: 'text' as const, text: 'Ready' }, fallback: 'Ready' }])('rejects a stale revision or kind conflict for $kind', presentation => {
    const before = { ...snapshot(), presentation: [document] };
    expect(applySessionChange(before, { type: 'presentation.updated', presentation }, 1)).toEqual({ type: 'presentation_conflict' });
  });

  it('trims snapshot lists even when the change does not update a list', () => {
    const tools = Array.from({ length: LIMITS.pageEntries + 1 }, (_, index) => ({ ...tool, id: `tool-${index}` }));
    const before = { ...snapshot(), tools };
    expect(applySessionChange(before, { type: 'tasks.updated' }, 1)).toEqual({ type: 'applied',
      snapshot: { ...before, revision: 1, history: { ...before.history, revision: 1 }, tools: tools.slice(1) } });
  });
});

describe('applySessionText', () => {
  it('starts and appends at code point offsets without changing the revision', () => {
    const before = snapshot(5);
    const start = applySessionText(before, delta('A'));
    const started = { ...before, activeStreams: [active] };
    expect(start).toEqual({ type: 'applied', snapshot: started });
    if (start.type !== 'applied') throw new Error('Expected the stream to start');
    expect(applySessionText(start.snapshot, delta('😀', 1))).toEqual({ type: 'applied',
      snapshot: { ...started, activeStreams: [{ ...active, text: 'A😀', offset: 2 }] } });
    expect(start.snapshot).toEqual(started);
    expect(before.activeStreams).toEqual([]);
  });

  it('leaves duplicate text unchanged', () => {
    expect(applySessionText({ ...snapshot(), activeStreams: [active] }, delta('A'))).toEqual({ type: 'unchanged' });
  });

  it('ignores completed and completion-only text before checking for mismatches or gaps', () => {
    const completed = snapshot();
    completed.history.entries = [message];
    completed.activeStreams = [{ ...active, message: 'next-message' }];
    expect(applySessionText(completed, delta('late', 2))).toEqual({ type: 'unchanged' });
    const completion = { ...snapshot(), activeStreams: [active], completionOnlyStreams: [waiting] };
    expect(applySessionText(completion, delta('late', 2, 'thinking', 'other-message'))).toEqual({ type: 'unchanged' });
  });

  it('reports message and kind mismatches before checking for a gap', () => {
    const before = { ...snapshot(), activeStreams: [active] };
    expect(applySessionText(before, delta('later', 3, 'thinking', 'other-message'))).toEqual({ type: 'stream_mismatch' });
    const wrongKind = delta('later', 3, 'thinking');
    expect(applySessionText(before, { ...wrongKind, stream: { ...wrongKind.stream, id: active.id } })).toEqual({ type: 'stream_mismatch' });
  });

  it('reports missing text as a gap with or without a prefix', () => {
    expect(applySessionText(snapshot(), delta('later', 3))).toEqual({ type: 'stream_gap' });
    expect(applySessionText({ ...snapshot(), activeStreams: [active] }, delta('later', 3))).toEqual({ type: 'stream_gap' });
  });

  it('reports a stream limit when the append exceeds the UTF-8 byte limit', () => {
    const text = '😀'.repeat(LIMITS.activeStreamBytes / 4);
    const offset = text.length / 2;
    const before = { ...snapshot(), activeStreams: [{ ...active, text, offset }] };
    expect(applySessionText(before, delta('x', offset))).toEqual({ type: 'stream_limit' });
  });
});

it('marks a stream completion-only with a default reason and replaces that reason by ID', () => {
  const before = { ...snapshot(), activeStreams: [active], completionOnlyStreams: [waiting] };
  const lost = completionOnly(before, active);
  const entry = { id: active.id, kind: active.kind, message: active.message, reason: 'lost' };
  expect(lost).toEqual({ ...before, activeStreams: [], completionOnlyStreams: [waiting, entry] });
  expect(completionOnly(lost, active, 'limit')).toEqual({ ...lost, completionOnlyStreams: [waiting, { ...entry, reason: 'limit' }] });
});
