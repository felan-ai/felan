import {
  LIMITS, classifyTextDelta, codePointLength, trimSnapshotLists, utf8Bytes,
  type KnownSessionChange, type SessionSnapshot, type TextStreamEvent,
} from '@felan-ai/session-protocol';

export type SessionChangeResult = { type: 'applied'; snapshot: SessionSnapshot } | { type: 'presentation_conflict' };
export type SessionTextResult = { type: 'applied'; snapshot: SessionSnapshot }
  | { type: 'unchanged' | 'stream_mismatch' | 'stream_gap' | 'stream_limit' };

const upsert = <T>(items: T[], value: T, key: (item: T) => string): T[] => {
  const index = items.findIndex(item => key(item) === key(value));
  return index < 0 ? [...items, value] : items.map((item, i) => i === index ? value : item);
};

export function completionOnly(snapshot: SessionSnapshot, stream: Pick<TextStreamEvent['stream'], 'id' | 'message' | 'kind'>,
  reason: 'lost' | 'limit' = 'lost'): SessionSnapshot {
  return { ...snapshot, activeStreams: snapshot.activeStreams.filter(item => item.id !== stream.id),
    completionOnlyStreams: upsert(snapshot.completionOnlyStreams, { message: stream.message, id: stream.id, kind: stream.kind, reason }, item => item.id) };
}

export function applySessionText(snapshot: SessionSnapshot, update: TextStreamEvent): SessionTextResult {
  const { stream } = update;
  const ended = snapshot.history.entries.some(message => message.id === stream.message);
  const waiting = snapshot.completionOnlyStreams.some(item => item.id === stream.id);
  const prefix = snapshot.activeStreams.find(item => item.id === stream.id);
  const kind = classifyTextDelta(prefix, update, ended ? 'completed' : waiting ? 'completion_only' : 'active');
  if (kind === 'ignore' || kind === 'duplicate') return { type: 'unchanged' };
  const openMessages = [...snapshot.activeStreams, ...snapshot.completionOnlyStreams].map(item => item.message);
  if (openMessages.some(message => message !== stream.message) ||
      (prefix && (prefix.message !== stream.message || prefix.kind !== stream.kind))) {
    return { type: 'stream_mismatch' };
  }
  if (kind === 'gap') return { type: 'stream_gap' };
  const text = (kind === 'append' ? prefix!.text : '') + update.text;
  const active = upsert(snapshot.activeStreams, { ...stream, text, offset: stream.offset + codePointLength(update.text) }, item => item.id);
  // UTF-8 needs at most three bytes per UTF-16 code unit, so ordinary deltas need no prefix encoding.
  if (active.length + snapshot.completionOnlyStreams.length > LIMITS.activeStreams ||
      (3 * text.length > LIMITS.activeStreamBytes && utf8Bytes(text) > LIMITS.activeStreamBytes) ||
      (3 * active.reduce((sum, item) => sum + item.text.length, 0) > LIMITS.activeStreamsBytes &&
        active.reduce((sum, item) => sum + utf8Bytes(item.text), 0) > LIMITS.activeStreamsBytes)) {
    return { type: 'stream_limit' };
  }
  return { type: 'applied', snapshot: { ...snapshot, activeStreams: active } };
}

export function applySessionChange(snapshot: SessionSnapshot, change: KnownSessionChange, revision: number): SessionChangeResult {
  let next = { ...snapshot, revision, history: { ...snapshot.history, revision } };
  switch (change.type) {
    case 'message.completed': {
      const entries = upsert(next.history.entries, change.message, item => item.id).slice(-LIMITS.pageEntries);
      next = { ...next, history: { ...next.history, entries },
        activeStreams: next.activeStreams.filter(item => item.message !== change.message.id),
        completionOnlyStreams: next.completionOnlyStreams.filter(item => item.message !== change.message.id) };
      break;
    }
    case 'tool.updated': next.tools = upsert(next.tools, change.tool, item => item.id); break;
    case 'run.updated': next.run = change.run; break;
    case 'queue.updated': next.queue = change.queue; break;
    case 'interaction.requested': next.interactions = upsert(next.interactions, change.interaction, item => item.id); break;
    case 'interaction.resolved': next.interactions = next.interactions.filter(item => item.id !== change.interaction.id); break;
    case 'metadata.updated': next = { ...next, title: change.title, state: change.state, residency: change.residency }; break;
    case 'cwd.updated':
      next.cwd = change.cwd;
      if (change.pendingCwd === undefined) delete next.pendingCwd;
      else next.pendingCwd = change.pendingCwd;
      break;
    case 'model.updated': next = { ...next, model: change.model, thinking: change.thinking }; break;
    case 'branch.updated': next = { ...next, branch: change.branch, history: { ...change.history, revision }, activeStreams: [], completionOnlyStreams: [] }; break;
    case 'policy.updated': next.policy = change.policy; break;
    case 'executions.changed': next.executionsGeneration = change.generation; break;
    case 'child.updated': next.children = upsert(next.children, change.child, item => item.session); break;
    // The daemon lists processes by last update, so trimming drops the same ones only if an update moves the process last.
    case 'process.updated': next.processes = [...next.processes.filter(item => item.id !== change.process.id), change.process]; break;
    case 'tasks.updated': break;
    case 'presentation.updated': {
      const presentation = change.presentation;
      const previous = next.presentation.find(item => item.id === presentation.id);
      if (previous && ['document', 'view', 'progress', 'status'].includes(presentation.kind) && (previous.kind !== presentation.kind
        || 'revision' in previous && 'revision' in presentation && presentation.revision <= previous.revision)) return { type: 'presentation_conflict' };
      next.presentation = upsert(next.presentation, presentation, item => item.id); break;
    }
    case 'presentation.removed': next.presentation = next.presentation.filter(item => item.id !== change.id); break;
    case 'catalog.updated': next.catalog = change.catalog; break;
    case 'stream.completion_only': next = completionOnly(next, change.stream, change.stream.reason); break;
  }
  return { type: 'applied', snapshot: trimSnapshotLists(next) };
}
