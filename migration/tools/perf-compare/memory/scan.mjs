import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';

export async function scan(client, op, params, session, seeded, firstPage) {
  let cursor, pages = 0, entries = 0;
  const digest = createHash('sha256'), fullDigest = createHash('sha256');
  const seen = new Set(), extra = [];
  do {
    const result = firstPage ?? (await client.request(op, { ...params, ...(cursor ? { cursor } : {}) }, session)).result;
    firstPage = undefined;
    assert(!cursor || cursor !== result.cursor, `${session}: ${op}: repeated cursor`);
    pages++;
    for (const entry of result.entries) {
      const id = op === 'session.history' ? entry.entryId : entry.id;
      assert(!seen.has(id), `${session}: ${op}: repeated entry ${id}`);
      seen.add(id);
      const value = op === 'session.history' ? [id, entry.role, entry.content] : [id, entry.parent ?? null, entry.kind];
      if (seeded.has(id)) {
        digest.update(JSON.stringify(value) + '\n');
        fullDigest.update(JSON.stringify(entry) + '\n');
      } else extra.push({ kind: entry.kind, role: entry.role });
      entries++;
    }
    cursor = result.cursor;
  } while (cursor);
  assert([...seeded].every(id => seen.has(id)), `${session}: ${op}: missing seed entries`);
  return { pages, entries, extra, digest: digest.digest('hex'), fullDigest: fullDigest.digest('hex') };
}
