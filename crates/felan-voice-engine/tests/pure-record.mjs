import assert from 'node:assert/strict';
import { readFile, writeFile, mkdir } from 'node:fs/promises';
import { holding, initialGesture, keyGesture, resetGesture } from '../../../original/apps/felan/dist/voice/engine/gesture.js';
import { Captions } from '../../../original/apps/felan/dist/voice/engine/captions.js';
import { Conversation } from '../../../original/apps/felan/dist/voice/engine/conversation.js';
import * as protocol from '../../../original/apps/felan/dist/voice/engine/protocol.js';
import * as instructions from '../../../original/apps/felan/dist/voice/engine/instructions.js';
import { SpeechActivity } from '../../../original/apps/felan/dist/voice/engine/speech.js';

if (process.version !== 'v22.23.4') throw new Error('Node 22.23.4 is required');

const cases = [];
const add = (kind, name, input, expected) => cases.push({ kind, name, input, expected });
const gestureCases = [
  ['single short tap', [['down', 0], ['up', 249]]],
  ['250 ms hold', [['down', 0], ['up', 250], ['down', 400]]],
  ['double at the limit', [['down', 0], ['up', 100], ['down', 400], ['up', 420]]],
  ['two separate presses', [['down', 0], ['up', 100], ['down', 401]]],
  ['key repeat', [['down', 0], ['down', 200], ['up', 330]]],
  ['tap latch', [['tap', 0], ['tap', 500]]],
  ['tap double', [['tap', 0], ['tap', 400]]],
  ['tap during a call', [['tap', 0], ['tap', 400]], true],
  ['two cancelled presses', [['down', 0], ['cancel', 30], ['down', 90], ['cancel', 120]]],
  ['cancel second press', [['down', 0], ['up', 30], ['down', 90], ['cancel', 120]]],
  ['cancel pending tap', [['down', 0], ['up', 30], ['cancel', 50], ['down', 90], ['up', 120]]],
  ['reset intercepted press', [['down', 0], ['reset', 50], ['up', 100], ['down', 120], ['up', 150]]],
  ['reset latch', [['tap', 0], ['reset', 50], ['tap', 60]]],
  ['mixed tap then press', [['tap', 0], ['down', 100], ['up', 150]]],
  ['mixed press then tap', [['down', 0], ['up', 50], ['tap', 100]]],
  ['repeated release and cancel', [['up', 0], ['cancel', 10], ['tap', 30], ['cancel', 50]]],
];
for (const [name, keys, inCall = false] of gestureCases) {
  let state = initialGesture;
  const expected = keys.map(([action, at]) => {
    const result = action === 'reset' ? { state: resetGesture(state) } : keyGesture(state, action, at, inCall);
    state = result.state;
    return {
      holding: holding(state), latched: state.latched,
      ...(state.press ? { press: { at: state.press.at, intercepted: !!state.press.intercepted, double: !!state.press.double } } : {}),
      ...(state.pending ? { pending: state.pending } : {}),
      ...(result.interrupt !== undefined ? { interrupt: result.interrupt } : {}),
      ...(result.toggleCall ? { toggleCall: true } : {}),
    };
  });
  add('gesture', name, { keys, inCall }, expected);
}

const captionsCases = [
  ['pause folding', [['delta', 'felan', '  It  works', null, 0], ['delta', 'felan', ' now. ', null, 1500], ['done', 'felan', 'It works now.']]],
  ['turn IDs and missing IDs', [['delta', 'user', 'Cool', 'a', 0], ['delta', 'user', ' stuff', null, 4000], ['delta', 'user', '.', 'b', 5000], ['done', 'user', 'Cool stuff.']]],
  ['action between folded pieces', [['delta', 'felan', 'Checking', null, 0], ['finish', 'felan'], ['action', 'Listed sessions'], ['delta', 'felan', ' now.', null, 10], ['done', 'felan', 'Checking now.']]],
  ['unmatched interrupted turn', [['delta', 'felan', 'Wait', null, 0], ['finish', 'felan'], ['delta', 'felan', 'Something', null, 1], ['done', 'felan', 'Something else']]],
  ['unmatched open caption', [['delta', 'felan', 'Wait', null, 0], ['done', 'felan', 'Something else']]],
  ['speaker boundaries', [['delta', 'felan', 'On it', null, 0], ['done', 'felan'], ['delta', 'felan', 'On it', null, 1], ['done', 'user', 'Thanks'], ['delta', 'felan', ' again', null, 2], ['done', 'felan', 'On it again.']]],
  ['merge boundary and transcriptless done', [['delta', 'user', 'a', null, 0], ['delta', 'user', 'b', null, 1499], ['delta', 'user', 'c', null, 2999], ['done', 'user'], ['done', 'user', ''], ['finish', 'felan']]],
  ['last done excludes old matching captions', [['done', 'user', 'Hello'], ['delta', 'user', 'Hello', null, 0], ['done', 'user', 'Hello again'], ['done', 'user', 'Hello again']]],
  ['unbounded first piece and bounded append', [['delta', 'user', '界'.repeat(2100), null, 0], ['delta', 'user', 'end', null, 1], ['done', 'user', '界'.repeat(2200)]]],
  ['evicted open caption', [['delta', 'user', 'old', 'a', 0], ...Array.from({ length: 42 }, (_, i) => ['action', `${i}`]), ['delta', 'user', 'new', null, 10], ['done', 'user', 'new']]],
  ['ECMAScript whitespace folding', [['delta', 'user', '\ufeffone\u00a0two', null, 0], ['finish', 'user'], ['delta', 'user', 'three\u2003four', null, 1], ['done', 'user', 'one two three four']]],
];
for (const [name, steps] of captionsCases) {
  const captions = new Captions();
  const expected = steps.map(([op, a, b, c, at]) => {
    let newTurn;
    if (op === 'delta') newTurn = captions.delta(a, b, c ?? undefined, at);
    if (op === 'done') captions.turnDone(a, b);
    if (op === 'finish') captions.finish(a);
    if (op === 'action') captions.action(a);
    return { entries: captions.entries, cursor: captions.cursor, after: captions.after(Math.max(0, captions.cursor - 2)), ...(newTurn !== undefined ? { newTurn } : {}) };
  });
  add('captions', name, steps, expected);
}

const conversations = [
  ['blank entries', [['add', { kind: 'user', text: ' \t\n' }], ['add', { kind: 'felan', text: '' }], ['add', { kind: 'action', text: ' ' }], ['add', { kind: 'update', update: 'question', origin: 'ambient', title: 'auth', text: '\n' }]]],
  ['ordered bound', [...Array.from({ length: 80 }, (_, i) => ['add', { kind: 'user', text: `${i}` }]), ['add', { kind: 'update', update: 'failed', origin: 'voice', title: 'auth', text: 'é'.repeat(3000) }]]],
  ['keyed replacement preserves position', [['add', { kind: 'user', text: 'a' }, 'a'], ['add', { kind: 'felan', text: 'b' }], ['add', { kind: 'action', text: 'updated' }, 'a'], ['add', { kind: 'user', text: ' ' }, 'a'], ['remove', 'missing'], ['remove', 'a']]],
  ['voice origin', [['add', { kind: 'update', update: 'finished', origin: 'voice', title: 'auth', text: 'Passed.' }]]],
  ['ambient origin', [['add', { kind: 'update', update: 'finished', origin: 'ambient', title: 'auth', text: 'Passed.' }]]],
  ['unicode bounds', [['add', { kind: 'user', text: '\ufeff' + '🔑'.repeat(900) + '\ufeff' }], ['add', { kind: 'felan', text: '\u0085preserve\u0085' }]]],
];
for (const [name, steps] of conversations) {
  const conversation = new Conversation();
  for (const [op, entry, key] of steps) {
    if (op === 'add') conversation.add(entry, key); else conversation.remove(entry);
  }
  add('conversation', name, steps, conversation.entries);
}

const providerInputs = [null, [], 1, 'text', {}, { type: 'unknown' },
  { type: 'input_transcript.added', item: { text: 'hello\u0000\u202e\nworld', turn_id: 'a' } },
  { type: 'output_transcript.added', item: { text: '界'.repeat(2100), user_bidi_turn_id: 'b' } },
  { type: 'input_transcript.added', item: { text: 'hello', turn_id: '', user_bidi_turn_id: 'valid' } },
  { type: 'input_transcript.added', item: { text: '', turn_id: 'a' } },
  { type: 'input_transcript.added', item: { text: 12 } },
  ...['assistant', 'user', 'tool', null].flatMap(role => ['turn.created', 'turn.done'].map(type => ({ type, turn: { role, id: 'a', transcript: 'text' } }))),
  { type: 'turn.done', turn: { role: 'assistant' } },
  { type: 'turn.done', turn: { role: 'user', transcript: '' } },
  { type: 'session.closed' }, { type: 'error' },
  { type: 'error', error: { message: ' \u0000\u2028\u2066 ' } },
  { type: 'error', error: { message: null }, message: 'top-level' },
  { type: 'error', error: { message: 0 }, message: 'ignored' },
  { type: 'error', error: { message: '\u001b[31mBad\n' + 'a'.repeat(500) } },
];
const delegation = item => ({ type: 'delegation.created', item: { type: 'delegation', target: 'client', id: 'd', content: [{ type: 'input_text', text: ' Do work ' }], ...item } });
providerInputs.push(delegation({}), delegation({ id: 'bad id' }), delegation({ target: 'server' }), delegation({ type: 'other' }), delegation({ content: {} }),
  delegation({ content: [null, { type: 'output_text', text: 'ignored' }, { type: 'input_text', text: 3 }, { type: 'input_text', text: 'yes' }] }),
  delegation({ content: [{ type: 'input_text', text: ' ' }] }),
  delegation({ content: [{ type: 'input_text', text: '界'.repeat(1365) + '界' }, { type: 'input_text', text: 'ignored' }] }),
  delegation({ content: [{ type: 'input_text', text: 'a'.repeat(4095) }, { type: 'input_text', text: '🔑' }, { type: 'input_text', text: 'x' }] }),
  delegation({ content: [{ type: 'input_text', text: 'a'.repeat(4096) }, { type: 'input_text', text: 'x' }] }));
providerInputs.forEach((value, i) => add('provider', `provider ${i}`, value, protocol.providerEvent(value) ?? null));
for (const value of [null, 1, [], {}, '', 'valid', 'a'.repeat(256), 'a'.repeat(257), '🔑'.repeat(128), '🔑'.repeat(129), 'a b', 'a\ufeffb', 'a\u0085b', 'a\u180eb', 'a\u202eb', 'a\u007fb']) {
  add('identifier', `identifier ${cases.length}`, value, protocol.identifier(value) ?? null);
}
for (const value of [null, [], {}, { x: 1 }, 's', 1]) add('record', `record ${cases.length}`, value, protocol.record(value) ?? null);
for (const text of [' plain ', '\ufefftrim\ufeff', 'a\u0085b', '\u061c\u200e\u200f\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069\u2028\u2029', 'A🔑界Z']) {
  for (const limit of [0, 1, 4, 100]) add('safeLine', `safe line ${cases.length}`, { text, limit }, protocol.safeLine(text, limit));
}
for (const limit of [0, 1, 2, 3, 4, 5, 6, 7, 8, 20]) add('utf8Prefix', `UTF-8 prefix ${limit}`, { text: 'A🔑界Z', limit }, protocol.utf8Prefix('A🔑界Z', limit));

const announcement = { id: 'u', session: 'auth', title: 'auth', kind: 'finished', text: 'Passed.' };
for (const kind of ['finished', 'failed', 'question']) {
  for (const [i, title] of ['x'.repeat(121), '🔒é'.repeat(100), '\u0000'.repeat(120)].entries()) {
    for (const origin of ['voice', 'ambient']) {
      const update = { ...announcement, kind, title, text: '🔑\n"\\\u0000'.repeat(300) };
      add('update', `original title ${i} ${origin} ${kind}`, { update, origin }, instructions.updateText(update, origin));
    }
  }
}
for (const origin of ['voice', 'ambient']) {
  for (const kind of ['finished', 'failed', 'question']) {
    for (const long of [false, true]) {
      const update = { ...announcement, kind, ...(long ? { title: '🔑'.repeat(100), text: '\n"\\\u0000界'.repeat(500) } : {}) };
      add('update', `${origin} ${kind} ${long}`, { update, origin }, instructions.updateText(update, origin));
    }
  }
}
for (const [title, text] of [['auth', 'Checking tests.'], ['🔑'.repeat(100), '\n"\\\u0000界'.repeat(500)]]) add('progress', `progress ${cases.length}`, { title, text }, instructions.progressText(title, text));
add('declined', 'declined delegation', null, instructions.DECLINED_DELEGATION_TEXT);
const session = { session: 'auth', title: 'auth', state: 'working', detail: 'Keep this detail' };
const history = Array.from({ length: 12 }, (_, i) => ({ kind: 'action', text: `${i}:` + '界'.repeat(300) }));
const manySessions = Array.from({ length: 13 }, (_, i) => ({ session: `id-${i}`, title: `session-${i}: ${'界'.repeat(100)}`, state: 'working', detail: 'é'.repeat(200) }));
const callCases = [
  {},
  { focus: 'auth', sessions: [session], language: 'Bulgarian' },
  { focus: 'auth', sessions: [{ ...session, title: '<title>\u2028\u2029"' }], conversation: [{ kind: 'user', text: 'Never include spoken turns' }, { kind: 'action', text: '<Read auth>' }, { kind: 'update', update: 'question', origin: 'ambient', title: 'auth', text: 'Use cache?' }], focusContext: { session: 'auth', title: 'auth', ask: '<ask>', answer: 'Answer' } },
  ...[{ session: 'other', title: 'other', ask: 'Wrong' }, { session: 'auth', title: 'auth' }, { session: 'auth', title: 'auth', ask: 'Request' }, { session: 'auth', title: 'auth', answer: 'Answer' }, { session: 'auth', title: 'auth', ask: '', answer: 'Answer' }].map(focusContext => ({ focus: 'auth', focusContext })),
  { focus: 'id-12', sessions: manySessions, conversation: Array.from({ length: 100 }, (_, i) => ({ kind: 'action', text: `entry-${i}: ${'🔑'.repeat(500)}` })) },
  { focus: 'id-0', sessions: Array.from({ length: 12 }, (_, i) => ({ session: `id-${i}`, title: '\u0000'.repeat(90), state: 'waiting', detail: '\u0000'.repeat(120) })), conversation: [{ kind: 'action', text: 'Read auth' }], focusContext: { session: 'id-0', title: 'auth', ask: 'Request', answer: 'Answer' } },
  { focus: 'auth', conversation: history, focusContext: { session: 'auth', title: 'auth', ask: 'ask-' + '界'.repeat(2900), answer: 'Answer' } },
  { focus: 'auth', sessions: [session], conversation: history, focusContext: { session: 'auth', title: 'auth', ask: '界'.repeat(5000), answer: 'Answer' } },
  { language: 'x'.repeat(20000) },
];
for (const [i, options] of callCases.entries()) {
  const input = { sessions: [], conversation: [], ...options };
  let expected;
  try { expected = { ok: instructions.callInstructions(input) }; } catch (error) { expected = { error: error.message }; }
  add('call', `call ${i}`, input, expected);
}
const routerCases = [
  { sessions: [], conversation: [] },
  { focus: 'auth', sessions: [session], conversation: [], language: 'Bulgarian' },
  { focus: 'auth', sessions: [session], conversation: [...Array.from({ length: 12 }, (_, i) => ({ kind: 'user', text: `Earlier request ${i}.` })), { kind: 'update', update: 'question', origin: 'ambient', title: 'auth', text: 'Use cache?' }, { kind: 'action', text: 'Read auth' }] },
  ...['voice', 'ambient'].map(origin => ({ sessions: [], conversation: [{ kind: 'update', update: 'failed', origin, title: 'auth', text: '🔑'.repeat(500) }] })),
  { focus: '\u0000'.repeat(256), sessions: Array.from({ length: 12 }, () => ({ session: '\u0000'.repeat(256), title: '\u0000'.repeat(90), state: 'waiting', detail: '\u0000'.repeat(120) })), conversation: Array.from({ length: 12 }, () => ({ kind: 'user', text: '\u0000'.repeat(300) })) },
  { focus: '<auth>\u2028\u2029', sessions: [{ ...session, title: '<title>\u2028\u2029', detail: '' }], conversation: [{ kind: 'user', text: '<request>' }] },
  { sessions: [], conversation: [], language: 'x'.repeat(40000) },
];
for (const [i, input] of routerCases.entries()) {
  let expected;
  try { expected = { ok: instructions.routerInstructions(input.focus, input.sessions, input.conversation, input.language) }; } catch (error) { expected = { error: error.message }; }
  add('router', `router ${i}`, input, expected);
}
for (const conversation of [
  [{ kind: 'user', text: ' Hello ' }, { kind: 'action', text: 'Read auth' }, { kind: 'update', update: 'finished', origin: 'voice', title: 'auth', text: 'Done' }, { kind: 'felan', text: '界'.repeat(1000) }, { kind: 'user', text: '  ' }, { kind: 'felan', text: '  ' }, { kind: 'user', text: 'Old request' }, { kind: 'user', text: 'Another old request' }],
  [{ kind: 'user', text: 'Do not answer this old request' }],
  Array.from({ length: 50 }, (_, i) => ({ kind: i % 2 ? 'felan' : 'user', text: `Turn ${i}` })),
]) add('initial', `initial ${cases.length}`, conversation, instructions.initialItems(conversation));

const speechCases = [
  ['quiet inferred turns', [['input', false, 0], ['tick', 1499], ['tick', 1500], ['output', false, false, 2000], ['tick', 3499], ['tick', 3500]]],
  ['detected input persists', [['input', true, 0], ['input', false, 2000], ['tick', 10000], ['inputDone']]],
  ['detected output persists', [['output', false, true, 0], ['output', true, false, 2000], ['tick', 10000], ['outputDone']]],
  ['interrupted deltas stay suppressed', [['playback', true], ['output', false, false, 0], ['interrupt', 1], ['output', false, false, 2], ['playback', true], ['outputDone'], ['output', false, true, 3], ['input', true, 4], ['outputDone'], ['inputDone'], ['output', false, false, 5], ['input', false, 6]]],
  ['playback interruption starts inferred turn', [['playback', true], ['interrupt', 0], ['interrupt', 1], ['playback', true], ['tick', 1500], ['output', false, false, 1501]]],
  ['new inferred turn unsuppresses', [['output', false, false, 0], ['input', false, 1], ['output', true, false, 2]]],
  ['detected turn ignores synthetic boundary', [['output', false, true, 0], ['interrupt', 1], ['output', true, false, 2], ['output', false, true, 3]]],
  ['simultaneous quiet timers', [['output', false, false, 0], ['input', false, 0], ['tick', 1500]]],
  ['close cancels only timers', [['input', false, 0], ['output', false, false, 1], ['close'], ['tick', 2000]]],
  ['quiet deadline refresh', [['input', false, 0], ['input', false, 1000], ['output', false, false, 1000], ['output', false, false, 2000], ['tick', 2500], ['tick', 3500]]],
];
for (const [name, steps] of speechCases) {
  let now = 0, id = 0, changes = 0, suppression;
  const pending = new Map();
  const timers = { setTimeout(fn, delay) { pending.set(++id, { fn, at: now + delay }); return id; }, clearTimeout(timer) { pending.delete(timer); } };
  const speech = new SpeechActivity(timers, value => { suppression = value; }, () => { changes++; });
  const expected = steps.map(([op, a, b, c]) => {
    changes = 0; suppression = undefined;
    if (op === 'input') { now = b; speech.input(a); }
    if (op === 'output') { now = c; speech.output(a, b); }
    if (op === 'inputDone') speech.inputDone();
    if (op === 'outputDone') speech.outputDone();
    if (op === 'interrupt') { now = a; speech.interrupt(); }
    if (op === 'playback') speech.playback(a);
    if (op === 'close') speech.close();
    if (op === 'tick') {
      now = a;
      const due = [...pending].filter(([, timer]) => timer.at <= now).sort((a, b) => a[1].at - b[1].at || a[0] - b[0]);
      for (const [key, timer] of due) { if (pending.delete(key)) timer.fn(); }
    }
    const deadline = pending.size ? Math.min(...[...pending.values()].map(timer => timer.at)) : null;
    return { userSpeaking: speech.userSpeaking, speaking: speech.speaking, changed: changes, deadline, ...(suppression !== undefined ? { suppression } : {}) };
  });
  add('speech', name, steps, expected);
}

const surrogates = [];
for (const kind of ['provider-transcript', 'caption-append']) {
  const prefix = 'a'.repeat(1999);
  const suffix = '🔑tail';
  let text;
  if (kind === 'provider-transcript') text = protocol.providerEvent({ type: 'input_transcript.added', item: { text: prefix + suffix } }).text;
  else {
    const captions = new Captions();
    captions.delta('user', prefix, undefined, 0);
    captions.delta('user', suffix, undefined, 1);
    text = captions.entries[0].text;
  }
  surrogates.push({ kind, prefix, suffix, serialized: JSON.stringify(text), utf8: Buffer.from(text).toString('utf8'), codeUnits: Array.from({ length: text.length }, (_, i) => text.charCodeAt(i)) });
}

assert.equal(process.versions.node, '22.23.4');
const original = (await readFile(new URL('../../../migration/ORIGINAL', import.meta.url), 'utf8')).trim();
const output = new URL('../fixtures/pure.json', import.meta.url);
await mkdir(new URL('../fixtures/', import.meta.url), { recursive: true });
const text = JSON.stringify({ original, node: process.version, cases, surrogates }, null, 2) + '\n';
if (process.argv.includes('--check')) assert.equal(await readFile(output, 'utf8'), text);
else await writeFile(output, text);
console.log(JSON.stringify({ cases: cases.length, kinds: Object.fromEntries([...new Set(cases.map(item => item.kind))].map(kind => [kind, cases.filter(item => item.kind === kind).length])) }));
