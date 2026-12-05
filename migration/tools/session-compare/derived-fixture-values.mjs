import { estimateProjectedContextTokens } from '../../../packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/compaction/compaction.js';
import { buildSessionProjection } from '../../../packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/session-manager.js';

export function compactionEstimates(rows, portableJsonPaths) {
  const entries = new Map(), estimates = [];
  for (const row of rows) {
    if (row.type === 'compaction' && Number.isSafeInteger(row.tokensBefore)) {
      const branch = [], seen = new Set();
      let id = row.parentId;
      while (typeof id === 'string' && entries.has(id) && !seen.has(id)) {
        const entry = entries.get(id);
        branch.push(entry);
        seen.add(id);
        id = entry.parentId;
      }
      if (id === null && branch.length) {
        branch.reverse();
        const raw = JSON.stringify(branch), portable = portableJsonPaths(raw);
        const estimate = branch => estimateProjectedContextTokens(buildSessionProjection(branch), branch).tokens;
        if (raw !== portable && estimate(branch) === row.tokensBefore) {
          const tokens = estimate(JSON.parse(portable));
          if (tokens !== row.tokensBefore) estimates.push([row.id, { raw: row.tokensBefore, portable: tokens }]);
        }
      }
    }
    if (row.type !== 'session') entries.set(row.id, row);
  }
  return estimates;
}

export function fallbackRequestSizes(rows, portableJsonPaths) {
  const sizes = new Map();
  for (const [index, row] of rows.entries()) {
    if (row.path !== '/v1/codex/responses' || row.upgrade !== 'refused') continue;
    const next = rows[index + 1];
    if (next?.path !== row.path || next.method !== 'POST' || typeof next.body !== 'string') continue;
    const raw = Buffer.byteLength(next.body), portable = Buffer.byteLength(portableJsonPaths(next.body));
    sizes.set(raw, sizes.has(raw) && sizes.get(raw) !== portable ? undefined : portable);
  }
  return sizes;
}
