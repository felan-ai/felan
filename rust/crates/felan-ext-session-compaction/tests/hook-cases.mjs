const text = (text) => ({ type: 'text', text });
const user = (content) => ({ role: 'user', content });
const assistant = (...content) => ({ role: 'assistant', content });
const call = (id, name, args = {}) => ({ type: 'toolCall', id, name, arguments: args });
const result = (toolCallId, toolName, output, details) => ({
  role: 'toolResult', toolCallId, toolName, isError: false, content: [text(output)],
  ...(details === undefined ? {} : { details }),
});
const size = (n) => 'x'.repeat(n * 1_024);
const canonical = [
  '## Goal', 'G', '## Constraints & Preferences', '(none)', '## Progress', 'P',
  '## Key Decisions', 'None', '## Next Steps', 'N', '## Critical Context', 'None',
].join('\n');
const split = (request, progress, suffix = 'Continue', summary = canonical) => [
  summary, '---', '**Turn Context (split turn):**', '## Original Request', request,
  '## Early Progress', progress, '## Context for Suffix', suffix,
].join('\n');
const checkpoint = (text = canonical, stopReason = 'stop', { cost, ...usage } = {}) => ({
  role: 'assistant', content: [{ type: 'text', text }], api: 'test', provider: 'test', model: 'model',
  usage: { input: 1, output: 1, cacheRead: 0, cacheWrite: 0, totalTokens: 2, ...usage,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0, ...cost } },
  stopReason, timestamp: 0,
});
const model = (provider, id, { promptCache, ...fields } = {}) => ({
  id, name: id, api: 'test', provider, baseUrl: 'https://unused.invalid', reasoning: false,
  input: ['text'], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
  ...(promptCache === undefined ? {} : { promptCache }), contextWindow: 0, maxTokens: 1_000, ...fields,
});
export const activeModel = model('test', 'model', { promptCache: { short: 300 }, maxTokens: 4_096 });
const tierModel = (id) => model('anthropic', id, { reasoning: true });
export const branch = [{ type: 'message', id: 'entry-1', parentId: null, timestamp: '', message: user('Fix login') }];
export const expiryMessages = [user('Fix login. Always run tests.'), user('Continue fixing login.'), checkpoint('Working on login.', 'stop', { cacheWrite: 100, cacheWrite1h: 0 })];
export const prepared = {
  firstKeptEntryId: 'keep-1', tokensBefore: 100, messagesToSummarize: [user('Fix login. Always run tests.')],
  turnPrefixMessages: [], fileOps: {}, settings: { enabled: true, reserveTokens: 16_384, keepRecentTokens: 20_000 },
};
const classifierPreparation = {
  messagesToSummarize: [user('Fix login.'), assistant(call('call-1', 'unknown_tool')),
    result('call-1', 'unknown_tool', `CLASSIFIER_FAILURE_OUTPUT ${'x'.repeat(120)}`)],
};
const classifierConfig = { method: 'classifier' };
const classifierFailure = { error: 'classifier unavailable' };
const oversized = { turnPrefixMessages: [user(size(65))] };
const toolCallResponse = { ...checkpoint(''), content: [call('call', 'read')] };
const cases = [];
const add = (name, spec = {}, variant = undefined) => cases.push({ name, variant, ...spec });

add('uses one active-model request and preserves Pi cut metadata', { response: checkpoint([
  '## Goal', 'Fix login', '## Constraints & Preferences', '- Run tests', '## Progress', 'Done',
  '## Key Decisions', 'None', '## Next Steps', 'Run tests', '## Critical Context', 'None',
].join('\n')) });
for (const [variant, settings] of [
  ['default', {}],
  ['HTTP idle timeout', { httpIdleTimeoutMs: 45_000 }],
  ['provider override', { httpIdleTimeoutMs: 45_000, retry: { provider: { timeoutMs: 12_000 } } }],
  ['provider override with idle timeout disabled', { httpIdleTimeoutMs: 'disabled', retry: { provider: { timeoutMs: 12_000 } } }],
  ['zero idle timeout', { httpIdleTimeoutMs: 0 }],
  ['disabled idle timeout', { httpIdleTimeoutMs: 'disabled' }],
  ['zero provider timeout', { httpIdleTimeoutMs: 45_000, retry: { provider: { timeoutMs: 0 } } }],
  ['negative idle timeout', { httpIdleTimeoutMs: -1 }],
  ['non-finite idle timeout', { httpIdleTimeoutMs: { nonFinite: 'Infinity' } }],
  ['non-finite provider timeout', { httpIdleTimeoutMs: 45_000, retry: { provider: { timeoutMs: { nonFinite: 'NaN' } } } }],
]) add('inherits %s', { settings }, variant);
add('tolerates unavailable settings without imposing a timeout', { settingsError: 'settings unavailable' });

const noisyOutput = `${'routine output\n'.repeat(500)}TOOL_OUTPUT_MIDDLE_SHOULD_BE_OMITTED${'routine output\n'.repeat(500)}final status`;
add('includes the actual split-turn prefix after saturated historical evidence', {
  reason: 'threshold',
  response: checkpoint(split('Use filesystem storage', 'Removed AWS', 'Publication continues', [
    '## Goal', 'Publish results', '## Constraints & Preferences', '(none)', '## Progress', 'In progress',
    '## Key Decisions', 'Filesystem first', '## Next Steps', 'Continue publication', '## Critical Context', 'AWS was removed',
  ].join('\n'))),
  preparation: {
    messagesToSummarize: [user('Publish a public results archive.'), ...Array.from({ length: 48 }, (_, index) =>
      result(`noise-${index}`, 'unknown_tool', `historical-noise-${index} ${size(4)}`))],
    turnPrefixMessages: [
      user('Use the filesystem first; defer Supabase or Vercel.'),
      assistant({ type: 'thinking', thinking: 'The user correction supersedes the earlier AWS approach.' },
        text('Remove the AWS SDK and S3 adapter before continuing.'), call('read-1', 'read', { path: 'src/config.ts' })),
      result('read-1', 'read', `FILE_BODY_SHOULD_BE_OMITTED\n${noisyOutput}`),
      assistant(call('patch-1', 'apply_patch', {
        input: `*** Begin Patch\n*** Update File: src/store.ts\n${'PATCH_BODY_SHOULD_BE_OMITTED\n'.repeat(500)}*** End Patch`,
      })),
      result('patch-1', 'apply_patch', 'Patch applied', { status: 'success', result: { changedFiles: ['src/store.ts'] } }),
      assistant(call('test-1', 'bash', { command: 'pnpm test' })), result('test-1', 'bash', `18 tests passed\n${noisyOutput}`),
    ],
  },
});
add('preserves assistant block order around an unmatched tool call', {
  reason: 'threshold', response: checkpoint(split('Inspect state', 'Inspection pending')),
  preparation: { turnPrefixMessages: [assistant(text('Before pending inspection.'),
    call('pending-read', 'read', { path: 'src/pending.ts' }), text('After pending inspection request.'))] },
});
add('accepts a large split-turn test outcome without dropping it', {
  reason: 'threshold', preparation: { turnPrefixMessages: [user(`Required narrative ${size(23)}`),
    assistant(call('test-1', 'bash', { command: 'pnpm test' })), result('test-1', 'bash', `26 tests passed ${'y'.repeat(2_048)}`)] },
});
add('reserves evidence capacity for an early split-turn test outcome', {
  reason: 'threshold', response: checkpoint(split('Inspect files', 'Verification passed')),
  preparation: { turnPrefixMessages: [assistant(call('early-test', 'bash', { command: 'pnpm test' }),
    ...Array.from({ length: 300 }, (_, i) => call(`read-${i}`, 'read', { path: `src/file-${i}.ts` }))),
    result('early-test', 'bash', 'Early verification: 28 tests passed'),
    ...Array.from({ length: 300 }, (_, i) => result(`read-${i}`, 'read', `file body ${i}`))] },
});
add('reserves preparation capacity for a split prefix after saturated history', {
  reason: 'threshold', response: checkpoint(split('Keep this request', 'None')),
  preparation: { messagesToSummarize: Array.from({ length: 600 }, (_, i) => user(`Historical message ${i}`)),
    turnPrefixMessages: [user('Keep this split-prefix request.')] },
});
add('accepts a previous summary larger than the removed result bound', {
  reason: 'threshold', preparation: { previousSummary: `Previous summary ${size(24)}` },
});
add('uses verified summary when classifier compaction is configured without a classifier', { config: classifierConfig });
for (const method of [undefined, 'summary']) add('uses a verified summary for method %j even with a classifier', {
  config: { method }, classifier: {}, preparation: classifierPreparation,
}, String(method));
add('accepts a non-empty summary that omits canonical headings instead of paying for native fallback', {
  response: checkpoint('Continue the login fix. Run tests next.'),
});
add('accepts a summary larger than 24 KiB', { response: checkpoint(`## Goal\n${size(25)}`) });
add('falls through to native compaction for an incomplete model response', { reason: 'threshold', response: checkpoint('## Goal\npartial', 'length') });
add('records bounded model request errors before native fallback', {
  reason: 'threshold', modelError: `provider failed: ${'x'.repeat(10_000)} Bearer secret`,
});
add('keeps user cancellation as cancellation instead of falling through', { reason: 'overflow', willRetry: true, aborted: true });
for (const [tier, id] of [['xhigh', 'claude-fable-5'], ['high', 'claude-opus-5'], ['medium', 'claude-sonnet-5'], ['low', 'claude-haiku-4-5']]) {
  add('selects the configured %s tier', { config: { model: tier }, available: [tierModel(id)] }, tier);
}
add('falls back to inherit when a configured tier is unavailable', { config: { model: 'low' } });
const gpt = model('openai', 'gpt-5-luna', { reasoning: true });
add('prefers the active model family and honors the configured session scope', {
  config: { model: 'low' }, available: [gpt, tierModel('claude-haiku-4-5')], scoped: [gpt],
});
add('prunes successful tool observations with an injected classifier', {
  config: classifierConfig,
  classifier: { answer: { type: 'choice', choice: 'obsolete', probabilities: { exact_contents: 0.05, outcome_only: 0.1, obsolete: 0.85 }, confidence: 0.8 } },
  preparation: { messagesToSummarize: [user('Fix login. Always run tests.'), assistant(call('call-1', 'unknown_tool')),
    result('call-1', 'unknown_tool', `OBSOLETE_TOOL_OUTPUT ${'x'.repeat(120)}`)] },
});
add('accepts a classifier transcript larger than 24 KiB', {
  config: classifierConfig,
  classifier: { answer: { type: 'choice', choice: 'outcome_only', probabilities: { exact_contents: 0.05, outcome_only: 0.9, obsolete: 0.05 }, confidence: 0.9 } },
  preparation: { messagesToSummarize: [user('Review the results.'), ...Array.from({ length: 100 }, (_, i) => [
    assistant(call(`call-${i}`, 'grep')), result(`call-${i}`, 'grep', `result-${i} ${'x'.repeat(400)}`),
  ]).flat()] },
});
add('falls back to verified summary when the classifier fails', {
  config: { method: 'classifier', model: 'low' }, classifier: classifierFailure, available: [tierModel('claude-haiku-4-5')], preparation: classifierPreparation,
});
add('sanitizes %s errors before falling back to verified summary', {
  config: classifierConfig, classifier: { error: `classifier failed: api_key\u0000=secret-value Bearer\u0000 bearer-secret ${'界'.repeat(2_000)}` },
  preparation: classifierPreparation,
}, 'classifier');
add('delegates an oversized classifier split-prefix directly to native compaction', {
  config: classifierConfig, classifier: {}, preparation: oversized,
});
add('falls back to native compaction only after classifier and summary requests fail', {
  config: classifierConfig, classifier: classifierFailure, modelError: 'summary unavailable', preparation: classifierPreparation,
});
add('cancels without a summary request when the classifier rejects after abort', {
  config: classifierConfig, classifier: { abort: true, error: 'classifier aborted' }, preparation: classifierPreparation,
});
add('logs skipped classifier runs', { config: classifierConfig, classifier: {} });
add('accepts a summary with bounded merged file lists, usage, and request telemetry', {
  response: checkpoint(`${canonical}\n<read-files>invented.ts</read-files>\n<modified-files>invented.ts</modified-files>`, 'stop', {
    input: 10, cacheRead: 200, cacheWrite: 90, output: 5, totalTokens: 305,
    cost: { input: 0.01, cacheRead: 0.02, cacheWrite: 0.03, output: 0.04, total: 0.1 },
  }),
  branch: [{ type: 'compaction', id: 'previous', details: { readFiles: ['prior.ts', 'changed.ts'], modifiedFiles: ['old.ts'] } }, ...branch],
  preparation: { fileOps: { read: ['read.ts', 'changed.ts'], written: ['changed.ts'] } }, latencyMs: 25,
});
for (const method of ['summary', 'classifier']) add('appends only collected file lists to the %s path', {
  config: { method }, classifier: {}, response: checkpoint(`${canonical}\n<read-files>invented.ts</read-files>`),
  preparation: { previousSummary: '<modified-files>stale.ts</modified-files>', fileOps: { read: ['read.ts', 'modified.ts'], edited: ['modified.ts'] } },
}, method);
add('logs fresh latency and omits the cache share for zero input', { response: checkpoint(canonical, 'stop', { input: 0 }), latencyMs: 37 });
for (const [stop, value, outcome] of [
  ['length', 'Partial checkpoint', 'rejected'], ['error', '', 'failed'], ['stop', '', 'rejected'], ['stop', 'All tests passed.', 'rejected'],
]) add('logs one fresh %s response with outcome %s', { response: checkpoint(value, stop) }, `${stop}, ${value || '(empty)'}, ${outcome}`);
add('keeps request logs best effort when the logger fails', { loggerFails: true });

for (const method of ['summary', 'classifier']) add('marks accepted expiry-triggered %s compaction', {
  expiry: true, config: { method }, classifier: {},
}, method);
for (const [name, response] of [
  ['incomplete', { response: checkpoint('partial', 'length') }], ['error', { response: checkpoint('', 'error') }],
  ['aborted', { response: checkpoint('', 'aborted') }], ['empty', { response: checkpoint('') }],
  ['unsupported', { response: checkpoint('All tests passed.') }], ['tool call', { response: toolCallResponse }],
  ['request error', { modelError: 'provider unavailable' }], ['timeout', { modelError: 'Request timed out' }],
]) add('cancels an expiry summary after %s without a native fallback diagnostic or warning', { expiry: true, ...response }, name);
add('consumes the expiry trigger when the expiry run is already aborted', {
  expiry: true, aborted: true, repeat: true, modelError: 'provider unavailable',
});
for (const succeeds of [true, false]) add('tries a verified summary after an expiry classifier failure (summary succeeds: %s)', {
  expiry: true, config: classifierConfig, classifier: classifierFailure, preparation: classifierPreparation,
  ...(succeeds ? {} : { modelError: 'summary unavailable' }),
}, String(succeeds));
for (const method of ['summary', 'classifier']) add('cancels an expiry %s preparation failure instead of falling back to native', {
  expiry: true, config: { method }, classifier: {}, preparation: oversized,
}, method);
add('cancels an expiry summary if the prompt exceeds model capacity', { expiry: true, model: { contextWindow: 1 } });
add('cancels an expiry summary if its model becomes unavailable', { expiry: true, noModelAfterSchedule: true });
for (const [config, expectedReason] of [
  [{ compactBeforeCacheExpiry: false }, 'disabled'], [{ minContextTokens: 0 }, 'compact'],
  [{ minContextTokens: 199_999 }, 'compact'], [{}, 'compact'], [{ model: 'low' }, 'compact'],
]) add('validates expiry configuration %j (%s)', {
  expiry: true, onlySchedule: true, config, available: [tierModel('claude-haiku-4-5')],
  ...(config.minContextTokens ? { contextTokens: 199_999 } : {}),
}, `${JSON.stringify(config)}, ${expectedReason}`);
for (const [method, hasClassifier, hasModel, expectedReason] of [
  ['summary', false, false, 'model-unavailable'], ['summary', true, false, 'model-unavailable'], ['summary', false, true, 'compact'],
  ['classifier', false, false, 'model-unavailable'], ['classifier', false, true, 'compact'], ['classifier', true, false, 'compact'],
]) add('checks expiry eligibility for %s (classifier: %s, model: %s)', {
  expiry: true, onlySchedule: true, config: { method }, ...(hasClassifier ? { classifier: {} } : {}), noModel: !hasModel,
}, `${method}, ${hasClassifier}, ${hasModel}, ${expectedReason}`);
add('keeps classifier usage metadata in the existing debug log', {
  config: classifierConfig, preparation: classifierPreparation,
  classifier: { metadata: { provider: 'test', model: 'classifier', usage: { requests: 1, inputTokens: 100, outputTokens: 10, costUsd: 0.01 } } },
});

export const defaultResponse = checkpoint();
export { cases };
