import type { Message } from '@felan-ai/session-protocol';

/**
 * Joins older history pages to a retained transcript that kept changing while they loaded. `seam` is the entry ID of the oldest
 * message in the snapshot whose cursor started the load. Returns undefined when the two can no longer be shown to meet, for
 * example after a branch change, so the caller reloads from its current snapshot.
 */
export function joinOlderHistory(older: readonly Message[], retained: readonly Message[], seam: string | undefined): Message[] | undefined {
  const through = older.at(-1)?.entryId;
  const overlap = through === undefined ? -1 : retained.findIndex(message => message.entryId === through);
  // Loaded entries replace retained copies of the same entries, whose message IDs can predate a daemon restart.
  if (overlap >= 0) return [...older, ...retained.slice(overlap + 1)];
  // A snapshot can drop its oldest entry before its cursor moves past it, so the retained copy, not the snapshot, continues the pages.
  if (seam === undefined ? retained.length === 0 : retained.some(message => message.entryId === seam)) return [...older, ...retained];
  return undefined;
}
