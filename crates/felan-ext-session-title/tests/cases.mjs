export function model(id = 'cheap', { provider = 'test', input = 1, output = 1, kinds = ['text'], name = id } = {}) {
  return {
    id, name, api: 'openai-completions', provider, input: kinds,
    cost: { input, output, cacheRead: 0, cacheWrite: 0 }, reasoning: false,
    contextWindow: 32_000, maxTokens: 4096,
  };
}

const current = model('active', { input: 5, output: 5 });
export const defaultModel = {
  ...current,
  thinkingLevelMap: { minimal: 'low' },
  baseUrl: 'https://private.invalid/v1', headers: { authorization: 'fixture only' },
};
export const defaultAvailable = [model()];
export const defaultSteps = ['user', 'user', 'shutdown'];
export const defaultPrompt = 'Review the authentication flow.';
export const defaultResponse = {
  role: 'assistant', content: [{ type: 'text', text: 'Title: "Review authentication flow."' }],
  api: 'openai-completions', provider: 'test', model: 'actual-provider-model',
  usage: { input: 37, output: 5, cacheRead: 7, cacheWrite: 0, totalTokens: 49,
    cost: { input: 0.01, output: 0.02, cacheRead: 0.003, cacheWrite: 0, total: 0.033 } },
  stopReason: 'stop', timestamp: 0,
};

const gated = stage => ({ [stage]: [{ wait: 'resolve' }] });
const manual = ['user', { op: 'name', name: 'Manual title' }, 'release', 'user', 'shutdown'];
const drain = ['user', 'shutdown-start', 'release', 'shutdown-join'];
const low = model('muse-spark-1.3-contributor-free', { input: 5, output: 5 });
const cheaper = model('cheaper', { input: 0, output: 0 });
const foreign = model(low.id, { provider: 'other', input: 0, output: 0 });
const image = model('image-only', { kinds: ['image'], input: 0, output: 0 });
const unavailable = model('foreign', { provider: 'other' });
const fail = error => ({ error });
const named = (label, fields = {}, steps = defaultSteps) => ({ label, fields, steps });
const hosted = (label, fields = {}, steps) => named(label, { entry: 'explicit', ...fields }, steps);
const title = (text, stopReason = 'stop') => ({ text, stopReason });
const persistTitle = (label, text) => hosted(label, {
  complete: [text.isWellFormed() ? title(text) : { textUtf16: text.split('').map(c => c.charCodeAt(0)) }],
  persist: [{}],
});

export const behavior = [
  named('missing Models', { entry: 'absent' }),
  ...['tui', 'rpc', 'json', 'print'].map(mode => named(`fresh ${mode}`, { mode })),
  named('named', { name: 'Manual title' }),
  named('resumed', { priorRole: 'user' }),
  named('forked', { parent: '/parent.jsonl' }),
  named('non-user history', { priorRole: 'assistant' }),
  named('preferred low tier and provider scope', { current: low, models: [cheaper, foreign, low] }),
  named('no current-provider text models', { models: [unavailable, image] }),
  named('revoked selection then new authorization', { discovery: [{ revoke: true }] }, [
    'user', { op: 'models', models: [model('newly-authorized')] }, 'user', 'shutdown',
  ]),
  named('discovery and completion retry cap', {
    discovery: [fail('private discovery details')],
    complete: [fail('private provider details'), fail('private provider details')],
  }, ['user', 'user', 'user', 'user', 'shutdown']),
  ...['discovery', 'complete'].flatMap(stage => [
    named(`manual rename during ${stage}`, gated(stage), manual),
    named(`shutdown drains ${stage}`, gated(stage), drain),
  ]),
  hosted('custom turn costs no attempt', { maxAttempts: 1 }, ['custom', 'user', 'shutdown']),
  hosted('publication waits for persistence and ignores overlapping turn', gated('persist'), [
    'user', 'user', 'release', 'user', 'shutdown',
  ]),
  hosted('shutdown drains persistence', gated('persist'), drain),
  hosted('manual rename during persistence', gated('persist'), manual),
  hosted('shutdown is silent on provider abort', { complete: [{ wait: 'abort' }] }, [
    'user', 'shutdown-start', 'shutdown-join',
  ]),
  hosted('timeout of late success', gated('complete'), ['user', 'before-timeout', 'timeout', 'release', 'user', 'shutdown']),
  hosted('timeout provider rejection retries', { complete: [{ wait: 'abort' }] }, [
    'user', 'before-timeout', 'timeout', 'user', 'shutdown',
  ]),
  hosted('empty-title code-point excerpt', { complete: [title('```' + '中'.repeat(196) + '😀文')] }),
  hosted('text blocks only, first non-fence line, length stop', {
    complete: [{ stopReason: 'length', content: [
      { type: 'thinking', thinking: 'not title text' },
      { type: 'text', text: '```text\r\n\r\nTiTLE \t: "Repair\u001b\u0085\uFEFF title?!"' },
      { type: 'text', text: 'Not the title' },
    ] }],
  }),
  hosted('unexpected stop reason retries', { complete: [title('Do not publish', 'toolUse')] }),
  hosted('completion retry succeeds', { complete: [fail('title model unavailable'), title('Recovered title')] }),
  hosted('explicit default retry cap', { complete: Array(4).fill(fail('boom')) }, ['user', 'user', 'user', 'user', 'shutdown']),
  hosted('declined preparation stops', { mode: 'print', prepare: [{ decline: true }] }),
  hosted('missing current model', { current: null }),
  hosted('prepared prompt replaces original', { prepare: [{ prompt: '\uFEFF  "quoted"\n\tpath\\name  \u00A0' }] }),
  hosted('explicit host can select a different provider', { prepare: [{ provider: 'other' }], models: [model(), unavailable] }),
  hosted('empty prepared prompt stops', { prepare: [{ prompt: '\uFEFF\u00A0\t' }] }),
  hosted('prefers low tier to free medium tier', { current: low, models: [model('big-pickle', { input: 0, output: 0 }), low] }),
  hosted('host preferred model and custom retry cap', { preferred: low, models: [model(), low], maxAttempts: 1,
    complete: [fail('temporary failure')] }),
  hosted('cost fallback and 4,000 character prompt cap', { models: [model('expensive', { input: 10, output: 10 }), model(), image] }, [
    { op: 'user', prompt: 'x'.repeat(10_000) }, 'shutdown',
  ]),
  named('prompt cap on code points', {}, [{ op: 'user', prompt: '中'.repeat(3_999) + '😀文' }, 'shutdown']),
  hosted('cost estimate counts UTF-16', { models: [model('input-heavy', { input: 1, output: 0 }), model('output-heavy', { input: 0, output: 10 })] }, [
    { op: 'user', prompt: '😀'.repeat(1_200) }, 'shutdown',
  ]),
  hosted('cost fallback locale tie', { models: [model('Zebra'), model('éclair'), model('apple')] }),
  hosted('low tier family, role, version and input order', {
    current: model('gpt-high'),
    models: [model('claude-haiku-9'), model('gpt-mini-99'), model('gpt-nano-1'), model('gpt-nano-2-A'), model('gpt-nano-2-B')],
  }),
  hosted('provider role exclusions and parameter threshold', {
    current: model('active', { provider: 'openrouter' }),
    models: [model('gpt-astra-nano', { provider: 'openrouter', input: 0, output: 0 }),
      model('claude-opus-haiku', { provider: 'openrouter', input: 0, output: 0 }),
      model('qwen-max-8b', { provider: 'openrouter', input: 0, output: 0 }),
      model('llama-32b', { provider: 'openrouter' })],
  }),
  hosted('provider family and syntax rules', {
    current: model('active', { provider: 'google-vertex' }),
    models: [model('mini-pro-15', { provider: 'google-vertex', input: 0, output: 0 }),
      model('gemini-2-flash_lite', { provider: 'google-vertex' })],
  }),
  hosted('persistence decline stops', { persist: [{ decline: true }] }),
  hosted('persistence failure retries', { persist: [fail('persistence failed'), {}] }),
  hosted('rename failure retries', { rename: [fail('rename failed')] }),
  hosted('failed reporter does not fall back', { reportError: 'throw', complete: [fail('private error')] }),
  hosted('failed skip reporter does not escape', { reportSkip: 'throw', prepare: [{ decline: true }] }),
  ...['absent', 'present'].map(reportError => hosted(`failure reporter ${reportError}`, { reportError,
    complete: [fail('title model unavailable')], notifyError: reportError === 'absent' }, ['user', 'shutdown'])),
  ...[0, 1.5, 9_007_199_254_740_992].map(maxAttempts => hosted(`invalid maxAttempts ${maxAttempts}`, { maxAttempts }, ['custom', 'user', 'shutdown'])),
  persistTitle('emoji cutoff', '中'.repeat(79) + '😀' + '文'.repeat(10)),
  persistTitle('astral CJK cutoff', '中'.repeat(79) + '𠮷' + '文'.repeat(10)),
  persistTitle('lone high surrogate cutoff', '中'.repeat(79) + '\uD800' + '文'.repeat(10)),
  persistTitle('lone low surrogate', 'Repair \uDC00 title'),
  persistTitle('at code point limit', '中'.repeat(30) + ' ' + '文'.repeat(48) + '😀'),
  persistTitle('word boundary at 30', 'a'.repeat(30) + ' ' + 'b'.repeat(60)),
  persistTitle('word boundary before 30', 'a'.repeat(29) + ' ' + 'b'.repeat(60)),
  persistTitle('UTF-16 word boundary at 30', '😀'.repeat(15) + ' ' + 'b'.repeat(80)),
  persistTitle('trailing whitespace cutoff', 'a'.repeat(79) + ' ' + 'b'.repeat(10)),
];

export const terminal = [
  ['named sessions', 'Session name', '/workspace/felan'],
  ['POSIX directories', null, '/workspace/felan/'],
  ['Windows directories', null, 'C:\\workspace\\felan\\'],
  ['filesystem roots', null, '/'],
  ['unsafe session names', 'Deploy\u001b]0;forged\u0007 title', '/workspace/felan'],
  ['unsafe directories', null, '/workspace/unsafe\u001b\u0007'],
  ['empty after cleanup', '\uFEFF\u0085', '/workspace/\u001b'],
  ['mixed separators', null, 'C:\\workspace/felan\\'],
  ['whitespace and controls', '\uFEFFLead\u0085\u2008Tail\uD7FF', '.'],
];
