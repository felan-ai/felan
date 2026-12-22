import type { Execution } from '@felan-ai/session-protocol';
import type { SessionClient } from './client.js';

/** Every execution below `session`, at any depth. The session's `executionsGeneration` changes whenever this list does. */
export async function listExecutions(client: Pick<SessionClient, 'request'>, session: string): Promise<Execution[]> {
  const rows: Execution[] = []; const cursors = new Set<string>(); let cursor: string | undefined;
  do {
    const response = await client.request('executions.list', { includeDescendants: true, limit: 100, ...(cursor === undefined ? {} : { cursor }) }, { session });
    if (response.outcome !== 'accepted') throw new Error(response.error.message);
    rows.push(...response.result.items);
    cursor = response.result.nextCursor;
    if (cursor !== undefined && (cursors.has(cursor) || rows.length > 4096)) throw new Error('Execution catalog did not advance.');
    if (cursor !== undefined) cursors.add(cursor);
  } while (cursor !== undefined);
  return rows;
}
