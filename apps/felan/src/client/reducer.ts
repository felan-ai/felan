import { applySessionChange, applySessionText, completionOnly } from '@felan-ai/session-client';
import {
  LIMITS, PublishedGitSchema, classifyRevision, parseSchema, utf8Bytes,
  type KnownSessionChange, type SessionEvent, type SessionSnapshot, type TextStreamEvent,
} from '@felan-ai/session-protocol';

type Update = SessionEvent | TextStreamEvent;
/** Why the client discarded its live view and asked the daemon for a new snapshot. */
export type RecoveryCause = 'revision_gap' | 'stream_mismatch' | 'stream_gap' | 'stream_limit' | 'presentation_conflict'
  | 'state_size_limit' | 'buffer_overflow' | 'stale_snapshot' | 'daemon_resync' | 'invalid_update';
export interface SessionState {
  readonly session: string;
  readonly snapshot?: SessionSnapshot;
  /** Conservative serialized size, reset to the exact size at each snapshot or limit check. */
  readonly snapshotBytes: number;
  readonly status: 'awaiting_snapshot' | 'live' | 'recovering' | 'blocked' | 'disconnected';
  readonly buffered: readonly Update[];
  readonly bufferedBytes: number;
  readonly bufferGeneration: number;
  readonly discardedRevision: number;
  readonly recoveryAttempts: number;
  readonly recoveryCause?: RecoveryCause;
  readonly recoveredStreams: readonly string[];
}
export type SessionAction =
  | { type: 'snapshot'; snapshot: SessionSnapshot; bufferGeneration?: number }
  | { type: 'update'; update: Update }
  | { type: 'recovery_started' }
  | { type: 'resync'; cause: RecoveryCause; discardedRevision?: number }
  | { type: 'disconnected' };

export function createSessionState(session: string): SessionState {
  return { session, snapshotBytes: 0, status: 'awaiting_snapshot', buffered: [], bufferedBytes: 0, bufferGeneration: 0, discardedRevision: 0, recoveryAttempts: 0, recoveredStreams: [] };
}

const MAX_RECOVERIES = 3;
const MAX_BUFFERED_EVENTS = 1024;

function buffer(state: SessionState, update: Update, cause?: RecoveryCause): SessionState {
  const bytes = utf8Bytes(JSON.stringify(update));
  if (state.buffered.length >= MAX_BUFFERED_EVENTS || state.bufferedBytes + bytes > LIMITS.unsentBytes) {
    const discardedRevision = state.buffered.reduce((revision, item) => 'rev' in item ? Math.max(revision, item.rev) : revision,
      'rev' in update ? Math.max(state.discardedRevision, update.rev) : state.discardedRevision);
    return { ...state, status: state.recoveryAttempts >= MAX_RECOVERIES ? 'blocked' : 'recovering', recoveryCause: 'buffer_overflow',
      buffered: [], bufferedBytes: 0, bufferGeneration: state.bufferGeneration + 1, discardedRevision };
  }
  return { ...state, status: state.status === 'awaiting_snapshot' ? state.status : 'recovering', ...(cause ? { recoveryCause: cause } : {}),
    buffered: [...state.buffered, update], bufferedBytes: state.bufferedBytes + bytes };
}

function applySnapshotUpdate(state: SessionState, snapshot: SessionSnapshot, update: Update): SessionState {
  // Payload bytes overcount replacements/removals and cover the small revision/offset growth.
  let snapshotBytes = state.snapshotBytes + utf8Bytes(JSON.stringify('rev' in update ? update.change : update));
  if (snapshotBytes > LIMITS.pageBytes) {
    snapshotBytes = utf8Bytes(JSON.stringify(snapshot));
    if (snapshotBytes > LIMITS.pageBytes) return buffer(state, update, 'state_size_limit');
  }
  return { ...state, snapshot, snapshotBytes };
}

function applyStream(state: SessionState, update: TextStreamEvent): SessionState {
  const snapshot = state.snapshot!;
  const result = applySessionText(snapshot, update);
  if (result.type === 'unchanged') return state;
  if (result.type === 'applied') return applySnapshotUpdate(state, result.snapshot, update);
  if (result.type === 'stream_gap') {
    const { stream } = update;
    if (state.recoveredStreams.includes(stream.id)) return applySnapshotUpdate(state, completionOnly(snapshot, stream), update);
    return buffer({ ...state, recoveredStreams: [...state.recoveredStreams, stream.id] }, update, 'stream_gap');
  }
  return buffer(state, update, result.type);
}

function applyEvent(state: SessionState, event: SessionEvent): SessionState {
  const snapshot = state.snapshot!;
  const order = classifyRevision(snapshot.revision, event.rev);
  if (order === 'duplicate') return state;
  if (order === 'gap') return buffer(state, event, 'revision_gap');
  const { change } = event;
  const result = applySessionChange(snapshot, change as KnownSessionChange, event.rev);
  if (result.type !== 'applied') return buffer(state, event, result.type);
  const next = result.snapshot;
  if (change.type === 'git.updated' && 'git' in change) next.git = parseSchema(PublishedGitSchema, change.git);
  if (change.type === 'cwd.updated') {
    if ('git' in change && change.git) next.git = parseSchema(PublishedGitSchema, change.git);
    else if (next.cwd !== snapshot.cwd) delete next.git;
  }
  return applySnapshotUpdate(state, next, event);
}

export function reduceSession(state: SessionState, action: SessionAction): SessionState {
  if (action.type === 'disconnected') return { ...state, status: 'disconnected', buffered: [], bufferedBytes: 0 };
  if (action.type === 'resync') return { ...state, status: state.recoveryAttempts >= MAX_RECOVERIES ? 'blocked' : 'recovering', recoveryCause: action.cause,
    ...(action.discardedRevision === undefined ? {} : { bufferGeneration: state.bufferGeneration + 1,
      discardedRevision: Math.max(state.discardedRevision, action.discardedRevision) }) };
  if (action.type === 'recovery_started') return { ...state, recoveryAttempts: state.recoveryAttempts + 1,
    status: state.recoveryAttempts >= MAX_RECOVERIES ? 'blocked' : state.status };
  if (action.type === 'snapshot') {
    const snapshot = action.snapshot;
    if (snapshot.session !== state.session) throw new Error('Snapshot session mismatch');
    if (state.snapshot && snapshot.revision < state.snapshot.revision) return reduceSession(state, { type: 'resync', cause: 'stale_snapshot' });
    const snapshotBytes = utf8Bytes(JSON.stringify(snapshot));
    if (snapshotBytes > LIMITS.pageBytes) return reduceSession(state, { type: 'resync', cause: 'state_size_limit' });
    // The attach caller retains its response; freezing the live view must not freeze that response.
    let next: SessionState = { ...state, snapshot: structuredClone(snapshot), snapshotBytes, status: 'live', buffered: [], bufferedBytes: 0 };
    for (const update of state.buffered) next = reduceSession(next, { type: 'update', update });
    // A snapshot requested before discarded updates cannot certify their cutover, especially unrevisioned text.
    if ((action.bufferGeneration ?? 0) !== next.bufferGeneration || next.snapshot!.revision < next.discardedRevision) return reduceSession(next, { type: 'resync', cause: 'stale_snapshot' });
    return next;
  }
  if (action.update.session !== state.session || state.status === 'blocked' || state.status === 'disconnected') return state;
  if (!state.snapshot || state.status !== 'live') return buffer(state, action.update);
  return 'rev' in action.update ? applyEvent(state, action.update) : applyStream(state, action.update);
}
