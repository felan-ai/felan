import { estimateProjectedContextTokens } from '../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/compaction/compaction.js';
import { buildSessionProjection } from '../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/session-manager.js';

const estimateTokens = branch => estimateProjectedContextTokens(buildSessionProjection(branch), branch).tokens;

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
        if (raw !== portable && estimateTokens(branch) === row.tokensBefore) {
          const tokens = estimateTokens(JSON.parse(portable));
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
    if (row.path !== '/v1/codex/responses' || row.method !== 'GET' || !['refused', 'stalled'].includes(row.upgrade)) continue;
    const next = rows[index + 1];
    if (next?.path !== row.path || next.method !== 'POST' || typeof next.body !== 'string') continue;
    const raw = Buffer.byteLength(next.body), portable = Buffer.byteLength(portableJsonPaths(next.body));
    sizes.set(raw, sizes.has(raw) && sizes.get(raw) !== portable ? undefined : portable);
  }
  return sizes;
}

export function normalizePowerlineContext(snapshot, rows, cwd, rewritePaths) {
  const [header, model, thinking, memory] = rows;
  if (rows.length !== 4 || header.type !== 'session' || header.id !== snapshot.session || header.cwd !== cwd ||
    snapshot.cwd !== cwd || snapshot.run?.state !== 'idle' || snapshot.model?.provider !== 'm1' || snapshot.model?.id !== 'script' ||
    model.type !== 'model_change' || model.provider !== 'm1' || model.modelId !== 'script' || model.parentId !== null ||
    thinking.type !== 'thinking_level_change' || thinking.parentId !== model.id || memory.type !== 'custom_message' ||
    memory.parentId !== thinking.id || memory.id !== snapshot.branch || memory.customType !== 'felan-memory-context' || memory.display !== false) return;
  if (!Array.isArray(snapshot.presentation)) return;
  const powerline = snapshot.presentation.filter(item => item?.hint?.id === 'felan.powerline' && item.hint.version === '3.0.0');
  const context = powerline.filter(({ kind, items }) => kind === 'view' && Array.isArray(items))
    .flatMap(({ items }) => items.filter(item => item?.id === 'context'));
  const status = (key) => {
    const matches = powerline.filter(item => item.kind === 'status' && item.key === `powerline-context-${key}`);
    return matches.length === 1 ? matches[0] : undefined;
  };
  const tokensStatus = status('tokens'), percentStatus = status('percent'), window = status('window');
  const contextWindow = 128000;
  if (context.length !== 1 || context[0].values?.segment !== 'context' || window?.value?.kind !== 'tokens' ||
    window.value.value !== contextWindow || window.fallback !== `Context window: ${contextWindow} tokens`) return;
  const branch = [model, thinking, memory], raw = JSON.stringify(branch), portable = rewritePaths(raw);
  if (portable === raw) return;
  const tokens = estimateTokens(branch), percent = tokens / contextWindow * 100;
  if (context[0].values.data !== JSON.stringify({ tokens, percent, contextWindow }) ||
    tokensStatus?.value?.kind !== 'tokens' || tokensStatus.value.value !== tokens || tokensStatus.fallback !== `Context: ${tokens} tokens` ||
    percentStatus?.value?.kind !== 'percent' || percentStatus.value.value !== percent || percentStatus.fallback !== `Context used: ${percent}%`) return;
  const portableTokens = estimateTokens(JSON.parse(portable));
  const tokenValue = `<fixture-context-tokens:${portableTokens}>`;
  const percentValue = `<fixture-context-percent:${portableTokens / contextWindow * 100}>`;
  context[0].values.data = JSON.stringify({ tokens: tokenValue, percent: percentValue, contextWindow });
  tokensStatus.value.value = tokenValue;
  tokensStatus.fallback = `Context: ${tokenValue} tokens`;
  percentStatus.value.value = percentValue;
  percentStatus.fallback = `Context used: ${percentValue}%`;
}
