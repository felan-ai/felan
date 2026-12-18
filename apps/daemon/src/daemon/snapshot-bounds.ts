import { LIMITS, type SessionSnapshot } from '@felan-ai/session-protocol';
import { jsonStringPrefix } from './message-bounds.js';

// Reserve half the client state cap for live updates and the attach response envelope.
/** @internal */
export const SNAPSHOT_BYTE_BUDGET = LIMITS.pageBytes / 2;

const bytes = (value: unknown): number => Buffer.byteLength(JSON.stringify(value));

/**
 * Names the newest entry of the next older history page. A transcript only appends, so the entries before it never change and the
 * cursor stays valid while the session runs, until a branch change drops that entry from the current branch. @internal
 */
export function encodeHistoryCursor(session: string, throughEntryId: string): string {
  return Buffer.from(JSON.stringify([session, throughEntryId])).toString('base64url');
}

/** @internal */
export function decodeHistoryCursor(session: string, cursor: string): string | undefined {
  let parsed: unknown;
  try { parsed = JSON.parse(Buffer.from(cursor, 'base64url').toString('utf8')); } catch { return undefined; }
  return Array.isArray(parsed) && parsed.length === 2 && parsed[0] === session && typeof parsed[1] === 'string' && parsed[1] ? parsed[1] : undefined;
}

/** Live state may exceed the target budget so attachment can still succeed. */
export function boundSnapshot(snapshot: SessionSnapshot, budget = SNAPSHOT_BYTE_BUDGET, historyEntryBytes?: readonly number[]): SessionSnapshot {
  if (!Number.isSafeInteger(budget) || budget < 1) throw new RangeError('Invalid snapshot byte budget.');
  if (historyEntryBytes && (historyEntryBytes.length !== snapshot.history.entries.length || historyEntryBytes.some(size => !Number.isSafeInteger(size) || size < 0))) {
    throw new RangeError('Invalid history entry byte sizes.');
  }
  let entriesSizes = historyEntryBytes;
  const knownEntriesBytes = entriesSizes && entriesSizes.reduce((sum, size) => sum + size, 0) + Math.max(0, entriesSizes.length - 1);
  let size = knownEntriesBytes === undefined ? bytes(snapshot) : bytes({ ...snapshot, history: { ...snapshot.history, entries: [] } }) + knownEntriesBytes;
  if (size <= budget) return snapshot;
  const tools = [...snapshot.tools];
  let history = snapshot.history;

  for (let index = 0; index < tools.length && size > budget; index++) {
    const tool = tools[index]!;
    if (tool.state === 'running' || !tool.output) continue;
    const empty = { ...tool, output: '', truncated: true };
    const before = bytes(tool);
    const available = budget - size + before - bytes(empty);
    const trimmed = { ...empty, output: available > 0 ? encodedPrefix(tool.output, available) : '' };
    tools[index] = trimmed;
    size += bytes(trimmed) - before;
  }

  if (size > budget && history.entries.length) {
    entriesSizes ??= history.entries.map(entry => bytes(entry));
    let entriesBytes = entriesSizes.reduce((sum, size) => sum + size, 0) + history.entries.length - 1;
    const outsideHistory = size - bytes({ ...history, entries: [] }) - entriesBytes;
    for (let removed = 1; removed <= snapshot.history.entries.length && size > budget; removed++) {
      const dropped = snapshot.history.entries[removed - 1]!;
      entriesBytes -= entriesSizes[removed - 1]! + (removed < snapshot.history.entries.length ? 1 : 0);
      history = { ...snapshot.history, entries: snapshot.history.entries.slice(removed), cursor: encodeHistoryCursor(snapshot.session, dropped.entryId) };
      size = outsideHistory + bytes({ ...history, entries: [] }) + entriesBytes;
    }
  }

  for (let index = 0; index < tools.length && size > budget;) {
    if (tools[index]!.state === 'running') { index++; continue; }
    size -= bytes(tools[index]) + (tools.length > 1 ? 1 : 0);
    tools.splice(index, 1);
  }

  return { ...snapshot, tools, history };
}

/** @internal */
export function encodedPrefix(text: string, budget: number): string { return jsonStringPrefix(text, budget); }
