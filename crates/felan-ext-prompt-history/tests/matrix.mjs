export function entry(id, content, second = 1) {
  return { type: 'message', id, parentId: null, timestamp: `2026-01-01T00:00:${String(second).padStart(2, '0')}Z`, message: { role: 'user', content } };
}

export const live = [
  entry('old', 'same'), entry('new', '\ufeff same ', 2),
  entry('parts', [{ type: 'text', text: 'hello ' }, { type: 'image', data: 'ignored' }, { type: 'text', text: 'world' }], 3),
];
export const fresh = [entry('fresh', 'fresh prompt', 4)];
export const textCases = [
  { id: 'empty', value: '' },
  { id: 'unicode-and-escapes', unit: '😀\n"\\needle', count: 30000 },
  { id: 'control-boundaries', unit: '\0\u0007\b\t\n\v\f\r\u001b\u0085\u2028\u2029', count: 2200 },
  { id: 'above-display-limit', unit: 'Z', count: 64 * 1024 * 1024 + 1 },
];
export const longPrompt = { prefix: 'first\n', unit: 'Z', count: 60000, suffix: '\n<script>[unsafe](file:///x)</script> & `a` \u001b\u0085\nlast' };
export const materialize = input => input.value ?? (input.prefix ?? '') + input.unit.repeat(input.count) + (input.suffix ?? '');

const samples = [
  'needle same', 'needle-other', 'needle another', 'Opus', 'openrouter openrouter/anthropic/claude-opus',
  'other openrouter', 'ΟΣ ος', '🙂🦊', '🙂 fox', '9abc', 'abc09', 'abc-9', 'İstanbul',
  'start/end', 'not-start end', 'あいう', 'a:aaa', 'aaaa', 'baaaaa', 'b-aaa',
].map((text, i) => ({ id: `item-${i}`, text, cwd: i % 4 === 0 ? '/other' : '/project', sessionLabel: 'saved', ...(i === 6 ? { sessionName: 'Exact Title' } : {}), timestamp: i % 3 === 0 ? 8 : i }));
samples.push({ ...samples[1], id: 'newest', cwd: '/other', timestamp: 100 });
export const fuzzy = {
  items: samples,
  queries: ['', '\ufeff \n', ' /// ', 'ndl oth', 'anth/opu', 'OPUS', '9ABC', 'abc9', 'start/end', '🙂', '🙂🦊', 'ΟΣ', 'exact/title', 'istanbul', 'ｘ', 'aaa', '\u0085', ' needle \ufeff / OTHER '],
};

export const collection = {
  metadata: { identity: 'test-session', cwd: '/project/./local/..', sessionLabel: 'display.jsonl', sessionName: '', timestampFallback: 1729 },
  entries: [
    ...live,
    entry('skip', '\u2000\t\ufeff'),
    entry('mixed', [null, 3, 'ignored', { type: 'text', text: ' left ' }, { type: 'text', text: false }, { type: 'image' }, { type: 'text', text: 'right' }]),
    { ...entry('other', 'ignore'), message: { role: 'assistant', content: 'ignore' } },
    { type: 'custom', id: 'custom', timestamp: 'invalid' },
    { ...entry('fallback', ' fallback '), timestamp: 'invalid' },
    { ...entry('date-only', ' date '), timestamp: '2026-12-01' },
    { ...entry('offset', ' offset '), timestamp: '1969-12-31T19:00:00.9999-05:00' },
  ],
};
export const invalidEntries = [null, { type: 'message' }, { type: 'message', message: null }];

const info = { id: 'session', root: 'session', title: 'Saved', cwd: '/project', updatedAt: 1, state: 'open' };
const checkpoint = { sessionId: 'session', revision: 'whole-journal-v1', branch: 'two', transcriptDigest: 'digest', byteLength: 1000 };
const first = entry('one', 'first');
const second = { ...entry('two', 'second'), parentId: 'one' };
const page = { sessionId: 'session', revision: 'whole-journal-v1', branch: 'two', entries: [first], nextCursor: 'next' };
const last = { sessionId: 'session', revision: 'whole-journal-v1', branch: 'two', entries: [second] };
export const service = { info, checkpoint, page, last };
export const serviceCases = [
  { id: 'pinned and unforgeable', steps: ['list', 'read', 'forged', 'other-host'] },
  { id: 'visible multi-page listing', list: [{ items: [info], nextCursor: 'more' }, { items: [{ ...info, id: 'untitled', title: '' }] }], steps: ['list', 'read'] },
  { id: 'foreign page', pages: [page, { ...last, sessionId: 'foreign' }], steps: ['list', 'read'] },
  { id: 'duplicate catalogue reference', list: [{ items: [info, info] }], steps: ['list'] },
  { id: 'diagnostic reference', list: [{ items: [{ ...info, diagnostic: 'inaccessible' }] }], steps: ['list'] },
  { id: 'empty reference id', list: [{ items: [{ ...info, id: '' }] }], steps: ['list'] },
  { id: 'empty catalogue cursor', list: [{ items: [], nextCursor: '' }], steps: ['list'] },
  { id: 'repeated catalogue cursor', list: [{ items: [], nextCursor: 'repeat' }], steps: ['list'] },
  { id: 'UTF-16 cursor at limit', largeCursor: { unit: '🙂', count: 2048 }, steps: ['list'] },
  { id: 'UTF-16 cursor over limit', largeCursor: { unit: '🙂', count: 2049 }, steps: ['list'] },
  { id: 'catalogue page entry limit', oversizedList: true, steps: ['list'] },
  { id: 'revision drift', pages: [{ ...page, revision: 'changed' }], steps: ['list', 'read'] },
  { id: 'branch drift', pages: [{ ...page, branch: null }], steps: ['list', 'read'] },
  { id: 'duplicate history id', pages: [page, { ...last, entries: [first] }], steps: ['list', 'read'] },
  { id: 'empty history id', pages: [{ ...last, entries: [{ ...first, id: '' }] }], steps: ['list', 'read'] },
  { id: 'history page entry limit', oversizedPage: true, steps: ['list', 'read'] },
  { id: 'repeated history cursor', pages: [page], steps: ['list', 'read'] },
  { id: 'checkpoint byte limit', checkpoint: { ...checkpoint, byteLength: 64 * 1024 * 1024 + 1 }, steps: ['list', 'read'] },
  { id: 'bad checkpoint session', checkpoint: { ...checkpoint, sessionId: 'other' }, steps: ['list', 'read'] },
  { id: 'bad checkpoint revision', checkpoint: { ...checkpoint, revision: '' }, steps: ['list', 'read'] },
  { id: 'bad checkpoint branch', checkpoint: { ...checkpoint, branch: '' }, steps: ['list', 'read'] },
  { id: 'sanitized read failure and cancellation', pages: [{ error: 'private session credentials' }], steps: ['list', 'read', 'abort-read'] },
  { id: 'sanitized catalogue failure', list: [{ error: '/private/session' }], steps: ['list'] },
  { id: 'journal exceeds byte limit', oversizedJournal: true, steps: ['list', 'read'] },
];

export const saved = [
  { id: 's1', cwd: '/project/.', title: 'saved-1', updatedAt: 1, entries: [entry('e1', 'needle same', 1)] },
  { id: 's2', cwd: '/other', title: 'saved-2', updatedAt: 2, entries: [entry('e2', 'needle other', 2)] },
  { id: 's3', cwd: '/project', title: 'saved-3', updatedAt: 3, entries: [entry('e3', 'needle same', 3)] },
];
export const many = Array.from({ length: 9 }, (_, i) => ({ id: `b${i}`, cwd: '/project', title: `saved-${i}`, updatedAt: 9 - i, entries: [] }));
export const makeBatchEntries = (session, count) => Array.from({ length: count }, (_, i) => entry(`${session.id}-${i}`, `${session.id} prompt ${i}`));
export const searchCases = [
  { id: 'project', scope: 'project', query: '', saved },
  { id: 'all', scope: 'all', query: '', saved },
  { id: 'fuzzy', scope: 'all', query: 'ndl oth', saved },
  { id: 'list failed', scope: 'all', query: '', listFailed: true, saved: [] },
  { id: 'one read failed', scope: 'all', query: '', saved: [{ ...saved[0], failed: true }, saved[1]] },
  { id: 'missing session', scope: 'all', query: '', saved: [{ ...saved[0], missing: true }, saved[1]] },
  { id: 'malformed stored message', scope: 'all', query: '', saved: [{ ...saved[0], entries: [{ ...entry('bad', ''), message: null }] }, saved[1]] },
  { id: 'empty catalogue', scope: 'project', query: '', saved: [] },
  { id: 'second batch fenced', scope: 'all', query: '', saved: many, maxBatches: 1 },
  { id: 'result bound', scope: 'all', query: '', saved: many, count: 20 },
];

export const invalidActions = [
  ['search', { values: {} }],
  ['search', { values: { query: 5, scope: 'all' } }],
  ['search', { values: { query: '', scope: 'unknown' } }],
  ['search', { longQuery: { unit: '🙂', count: 1025 } }],
  ['search', { values: { query: '', scope: 'all', extra: true } }],
  ['search', { values: { query: '', scope: 'all' }, stale: true }],
  ['detail', { itemId: 'foreign' }],
  ['detail', { elementId: 'foreign' }],
  ['insert', {}],
  ['close', { values: { extra: true } }],
  ['search', { values: { query: '', scope: 'all' }, outcome: 'cancel' }],
  ['search', { values: { query: '', scope: 'all' }, signalAborted: true }],
];
