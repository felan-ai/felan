import {
  LIMITS, SNAPSHOT_RULES_VERSION, readStoredRow, snapshotPart,
  type ClientOpenSession, type ClientStoredRow, type ClientStoredSession, type Message, type SessionSnapshot, type TextStreamEvent,
} from '@felan-ai/session-protocol';
import { applySessionChange, applySessionText, completionOnly } from './session-state.js';

export type HistoryPage = SessionSnapshot['history'];
export type UnavailablePart = 'cwd' | 'catalog' | 'policy' | 'branch' | 'model';
export type UnreadableRows = Readonly<{ newer: boolean; invalid: boolean }>;

export interface StoredFold {
  snapshot: SessionSnapshot;
  runKnown: boolean;
  modelKnown: boolean;
  unreadable: UnreadableRows;
  positions: ReadonlyMap<string, number>;
}

const branch = 'stored';
export const historyCursor = (before: number, archived = false) => `stored:${before}${archived ? ':archive' : ''}`;
export function readHistoryCursor(cursor: string): { before: number; archived: boolean } | undefined {
  const match = /^stored:([1-9][0-9]*)(:archive)?$/.exec(cursor);
  const before = Number(match?.[1]);
  if (Number.isSafeInteger(before)) return { before, archived: match?.[2] !== undefined };
}
const placeholderParts = Object.freeze(['cwd', 'catalog', 'policy', 'branch'] as const);
const withoutModel = Object.freeze([...placeholderParts, 'model'] as const);
export const unavailableParts = (modelKnown: boolean): readonly UnavailablePart[] => modelKnown ? placeholderParts : withoutModel;

export function foldOpen(reply: ClientOpenSession): { fold: StoredFold; partial: boolean; before: number; snapshotRows: readonly ClientStoredRow[] } {
  const { session, page } = reply;
  const storedSnapshot = reply.snapshot ?? reply.partialSnapshot;
  const before = page.rows[0]?.seq ?? Math.min(session.lastSeq + 1, Number.MAX_SAFE_INTEGER);
  // A snapshot that ends before the page starts misses the rows between them, so its parts may have ended since.
  const usable = storedSnapshot?.rulesVersion === SNAPSHOT_RULES_VERSION && storedSnapshot.seq >= before - 1;
  const snapshot: SessionSnapshot = {
    session: session.session, root: session.session, ...(session.parent ? { parent: session.parent } : {}),
    revision: 0, cwd: '/', title: session.title, state: session.state, residency: 'evicted', branch,
    // Older rows can already be in the archive when the open page has no more database rows.
    history: { branch, revision: 0, entries: [], ...(before > 1 ? { cursor: historyCursor(before) } : {}) },
    model: { provider: 'unavailable', id: 'unavailable' }, thinking: 'off', run: { state: session.runState }, queue: [],
    catalog: { tools: [], commands: [], models: [] }, policy: { effective: 'host-default', generation: 0 },
    interactions: [], children: [], processes: [], tools: [], presentation: [], activeStreams: [], completionOnlyStreams: [],
  };
  const snapshotRows = usable ? storedSnapshot.rows : [];
  const merged = new Map<number, ClientStoredRow>();
  for (const row of snapshotRows) merged.set(row.seq, row);
  for (const row of page.rows) merged.set(row.seq, row);
  const rows = [...merged.values()].sort((a, b) => a.seq - b.seq);
  const fold = foldRows({ snapshot, runKnown: false, modelKnown: false, unreadable: { newer: false, invalid: false }, positions: new Map() }, rows);
  return { fold, partial: !reply.snapshot || !usable, before, snapshotRows };
}

export function foldRows(fold: StoredFold, rows: readonly ClientStoredRow[]): StoredFold {
  if (!rows.length) return fold;
  let { snapshot, runKnown, modelKnown, unreadable } = fold;
  const positions = new Map(fold.positions);
  for (const row of rows) {
    const result = readStoredRow(row);
    if (result.kind !== 'event') { unreadable = { ...unreadable, [result.kind]: true }; continue; }
    const { change } = result.event;
    if (change.type === 'child.updated') continue;
    const applied = applySessionChange(snapshot, change, row.seq);
    if (applied.type !== 'applied') continue;
    const previous = snapshot;
    snapshot = applied.snapshot;
    if (change.type === 'stream.completion_only') snapshot = boundStreams(snapshot);
    const part = snapshotPart(change);
    if (part?.part === 'run') runKnown = true;
    if (part?.part === 'model') modelKnown = true;
    if (part?.endsParts?.includes('tool')) {
      snapshot = { ...snapshot, tools: snapshot.tools.map(tool => tool.state === 'running' ? { ...tool, state: 'interrupted' } : tool) };
    }
    if (change.type === 'message.completed' && !positions.has(change.message.id)) {
      positions.set(change.message.id, row.seq);
      if (previous.history.entries.length === LIMITS.pageEntries) {
        positions.delete(previous.history.entries[0]!.id);
        snapshot = { ...snapshot, history: { ...snapshot.history, cursor: historyCursor(positions.get(snapshot.history.entries[0]!.id)!) } };
      }
    }
  }
  return { snapshot, runKnown, modelKnown, unreadable, positions };
}

export function atPosition(fold: StoredFold, cursor: number, stored?: ClientStoredSession): StoredFold {
  let { snapshot } = fold;
  if (stored) {
    const parent = stored.session;
    const root = snapshot.root;
    snapshot = { ...snapshot, title: stored.title, state: stored.state,
      run: fold.runKnown ? snapshot.run : { state: stored.runState },
      children: (stored.children ?? []).map(({ session, title, state, runState }) => ({ session, parent, root, title, state, run: { state: runState } })),
      processes: (stored.processes ?? []).map(process => ({ ...process, session: parent, root, controllable: false, outputOffset: 0 })),
    };
  }
  if (snapshot.revision !== cursor) snapshot = { ...snapshot, revision: cursor, history: { ...snapshot.history, revision: cursor } };
  return snapshot === fold.snapshot ? fold : { ...fold, snapshot };
}

export function foldText(snapshot: SessionSnapshot, text: TextStreamEvent): SessionSnapshot {
  let result = applySessionText(snapshot, text);
  if (result.type === 'stream_mismatch') {
    snapshot = { ...snapshot,
      activeStreams: snapshot.activeStreams.filter(item => item.message === text.stream.message &&
        (item.id !== text.stream.id || item.kind === text.stream.kind)),
      completionOnlyStreams: snapshot.completionOnlyStreams.filter(item => item.message === text.stream.message) };
    result = applySessionText(snapshot, text);
  }
  if (result.type === 'applied') return result.snapshot;
  if (result.type === 'stream_limit') return boundStreams(completionOnly(snapshot, text.stream, 'limit'));
  // Without a prefix, applySessionText accepts the host's replay only from offset zero.
  if (result.type === 'stream_gap' && snapshot.activeStreams.some(item => item.id === text.stream.id)) {
    const reset = { ...snapshot, activeStreams: snapshot.activeStreams.filter(item => item.id !== text.stream.id) };
    return text.stream.offset === 0 ? foldText(reset, text) : reset;
  }
  return snapshot;
}

function boundStreams(snapshot: SessionSnapshot): SessionSnapshot {
  const { activeStreams, completionOnlyStreams } = snapshot;
  const excess = activeStreams.length + completionOnlyStreams.length - LIMITS.activeStreams;
  if (excess <= 0) return snapshot;
  // Keep the new marker even when every other slot holds live text.
  const dropMarkers = Math.min(excess, completionOnlyStreams.length - 1);
  return { ...snapshot, completionOnlyStreams: completionOnlyStreams.slice(dropMarkers), activeStreams: activeStreams.slice(excess - dropMarkers) };
}

export function retainText(fold: StoredFold, previous: SessionSnapshot): StoredFold {
  const { activeStreams, completionOnlyStreams, history } = fold.snapshot;
  const completed = new Set(history.entries.map(item => item.id));
  const occupied = new Set([...activeStreams, ...completionOnlyStreams].map(item => item.id));
  const canRetain = (item: { message: string; id: string }) => !completed.has(item.message) && !occupied.has(item.id);
  const room = LIMITS.activeStreams - occupied.size;
  const keepActive = previous.activeStreams.filter(canRetain).slice(0, room);
  const keepCompletion = previous.completionOnlyStreams.filter(canRetain).slice(0, room - keepActive.length);
  if (!keepActive.length && !keepCompletion.length) return fold;
  return { ...fold, snapshot: { ...fold.snapshot, activeStreams: [...activeStreams, ...keepActive],
    completionOnlyStreams: [...completionOnlyStreams, ...keepCompletion] } };
}

export function historyMessages(rows: readonly ClientStoredRow[], known: ReadonlySet<string>): { entries: Message[]; unreadable: UnreadableRows } {
  const messages = new Map<string, Message>();
  const unreadable = { newer: false, invalid: false };
  for (const row of rows) {
    const read = readStoredRow(row);
    if (read.kind !== 'event') unreadable[read.kind] = true;
    else if (read.event.change.type === 'message.completed') {
      const { message } = read.event.change;
      if (!known.has(message.id)) messages.set(message.id, message);
    }
  }
  return { entries: [...messages.values()], unreadable };
}
