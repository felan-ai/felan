import { readFile, writeFile } from 'node:fs/promises';
import { assertOriginal } from '../../../migration/tools/original/setup.mjs';
import { stripTypeScriptTypes } from 'node:module';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import { Attachments, ToolError } from '../../../original/apps/felan/dist/voice/sessions/client.js';
import { createVoiceSessions, VOICE_INTERACTION_KINDS } from '../../../original/apps/felan/dist/voice/sessions/index.js';
import { executeTool, readFocusContext, tools } from '../../../original/apps/felan/dist/voice/sessions/tools.js';
import { SessionWatcher } from '../../../original/apps/felan/dist/voice/sessions/watcher.js';
import * as text from '../../../original/apps/felan/dist/voice/sessions/text.js';
import { voiceQuestions } from '../../../original/apps/felan/dist/voice/sessions/questions.js';
import { stripVoiceRequest, voiceRequest } from '../../../original/apps/felan/dist/voice/sessions/voice-request.js';
import { LIMITS } from '../../../original/packages/session-protocol/dist/index.js';

assert.equal(process.versions.node, '22.23.4', 'Record with Node 22.23.4.');
assertOriginal();
const root = new URL('../../../', import.meta.url);
const original = new URL('original/', root);
const dataModule = source => `data:text/javascript;base64,${Buffer.from(source).toString('base64')}`;
const strip = async path => stripTypeScriptTypes(await readFile(new URL(path, original), 'utf8'));
const snapshotModule = dataModule(await strip('apps/felan/test/client-fixtures.ts'));
const fixtureSource = (await strip('apps/felan/test/voice/fixtures/sessions-client.ts'))
  .replaceAll("'@felan-ai/ext-ask-user/data'", JSON.stringify(new URL('packages/ext-ask-user/dist/data.js', original).href))
  .replaceAll("'@felan-ai/session-protocol'", JSON.stringify(new URL('packages/session-protocol/dist/index.js', original).href))
  .replaceAll("'../../client-fixtures.js'", JSON.stringify(snapshotModule));
const { FakeSessionClient, askUserForm, askUserQuestion, interaction, message } = await import(dataModule(fixtureSource));
const clone = value => JSON.parse(JSON.stringify(value));
const BASE = 1_700_000_000_000;
const savedNow = Date.now;
let now = BASE;
Date.now = () => now;
const signal = aborted => aborted ? AbortSignal.abort() : new AbortController().signal;
const call = (name, args = {}, extra = {}) => ({ op: 'tool', name, arguments: JSON.stringify(args), ...extra });
const update = (session, patch) => ({ op: 'update', session, patch });
const ask = (request, id = 'question', extra = {}) => ({ ...interaction('work', id, request), ...extra });
const select = { kind: 'select', title: 'Which database?', choices: [
  { id: 'postgres-id', title: 'PostgreSQL', description: 'A separate server' }, { id: 'sqlite-id', title: 'SQLite' },
], multiple: false };
const form = (...questions) => ({ kind: 'form', form: askUserForm(questions) });
const question = data => askUserQuestion(data);
const wizard = form(question({ allowMultiple: true, allowFreeform: true, context: 'For the local app.' }),
  question({ id: 'name', header: 'Name', question: 'What name?', options: [], allowFreeform: true }));
const history = entries => ({ revision: 1, branch: 'branch', entries });
const row = (session, patch = {}, lastActivity) => ({ session, patch, ...(lastActivity === undefined ? {} : { lastActivity }) });
const cases = [];

async function record(name, kind, options, rows, actions, extra = {}) {
  now = options.now ?? BASE;
  const client = new FakeSessionClient();
  for (const item of rows) client.add(item.session, item.patch, item.lastActivity);
  for (const [cursor, page] of Object.entries(extra.older ?? {})) client.older.set(cursor, page);
  Object.assign(client, extra.flags ?? {});
  const initial = clone({ now, cwd: '/voice-process', ...options,
    sessions: [...client.sessions].map(([session, snapshot]) => ({ snapshot, lastActivity: client.activity.get(session) })),
    older: Object.fromEntries(client.older), flags: extra.flags ?? {} });
  let io = [];
  for (const name of ['request', 'attach', 'detach']) {
    const originalMethod = client[name].bind(client);
    client[name] = async (...args) => {
      const event = name === 'request' ? { kind: name, op: args[0], params: args[1], ...(args[2]?.session ? { session: args[2].session } : {}) }
        : { kind: name, session: args[0] };
      io.push(event);
      try { const response = await originalMethod(...args); event.response = clone(response); return response; }
      catch (error) { event.error = error.message; throw error; }
    };
  }
  let voice;
  let focus = options.focus;
  const attachments = kind === 'watcher' ? new Attachments(client) : undefined;
  const watcher = attachments ? new SessionWatcher(client, attachments) : undefined;
  if (watcher) watcher.reset();
  else voice = createVoiceSessions({ client, cwd: initial.cwd, focus, now: () => now });
  const fullFraming = new Map();
  const questionReads = new Map();
  const context = { client, attachments, cwd: initial.cwd, fullFraming, questionReads, now: () => now,
    focus: () => focus, setFocus: id => { focus = id; }, runStarted: (snapshot, id) => watcher.runStarted(snapshot, id) };
  const recorded = [];
  for (const action of clone([...actions, ...(actions.at(-1)?.op === 'close' ? [] : [{ op: 'close' }])])) {
    io = [];
    let output;
    let error;
    try {
      switch (action.op) {
        case 'tool': {
          const toolCall = { name: action.name, arguments: action.arguments, callId: 'call' };
          if (voice) output = JSON.parse(await voice.execute(toolCall, signal(action.aborted), action.transcript));
          else {
            try { output = await executeTool({ ...context, transcript: action.transcript }, toolCall, signal(action.aborted)); }
            catch (caught) { output = caught instanceof ToolError ? { error: caught.message, ...caught.data }
              : { error: action.aborted ? 'Voice tool call cancelled.' : 'Voice tool call could not be completed.' }; }
            finally { for (const id of attachments.ids()) if (!watcher.keep(id)) await attachments.detach(id); }
          }
          break;
        }
        case 'poll': now += action.advance ?? 2500; output = await watcher.poll(focus, signal(action.aborted)); break;
        case 'update': client.update(action.session, action.patch); break;
        case 'add': client.add(action.session, action.patch, action.lastActivity); break;
        case 'remove': client.sessions.delete(action.session); break;
        case 'flags': Object.assign(client, action.values); break;
        case 'clock': now = action.now; break;
        case 'focus': if (voice) voice.setFocus(action.session); else focus = action.session; break;
        case 'focus_context': {
          if (voice) output = await voice.focusContext(signal(action.aborted));
          else {
            const cancel = signal(action.aborted);
            try {
              cancel.throwIfAborted();
              if (focus) {
                const snapshot = await attachments.attach(focus);
                cancel.throwIfAborted();
                output = await readFocusContext(client, snapshot, cancel);
              }
            } catch { output = undefined; }
            finally { for (const id of attachments.ids()) if (!watcher.keep(id)) await attachments.detach(id); }
          }
          break;
        }
        case 'delivered': watcher.delivered(action.id); break;
        case 'reset': watcher.reset(); break;
        case 'close': if (voice) await voice.close(); else for (const id of attachments.ids()) await attachments.detach(id); break;
        default: throw new Error(`Unknown recorder action ${action.op}`);
      }
    } catch (caught) { error = caught.message; }
    recorded.push({ input: action, expected: clone({ ...(output === undefined ? {} : { output }), ...(error ? { error } : {}),
      io, focus: (voice ? voice.focus() : focus) ?? null, bindings: [...client.bindings], peak: client.peak }) });
  }
  assert.equal(client.bindings.size, 0, `${name} leaked attachments`);
  cases.push({ name, kind, initial, actions: recorded });
}

await record('validation-before-attachment', 'tools', { focus: 'work' }, [row('work')], [
  { op: 'tool', name: 'read_session', arguments: '{' }, call('unknown'), call('list_sessions', { unexpected: 'x' }),
  call('list_sessions', { query: null }), call('cancel_run'), call('focus_session', { session_id: 'other' }, { aborted: true }),
  call('read_session', { limit: 100 }), call('send_message', { text: '' }), call('send_message', { text: 'a\0b' }),
  call('send_message', { text: 'Hi', delivery: 'send' }),
]);
await record('list-bounded-search-and-child-filter', 'tools', {}, Array.from({ length: 250 }, (_, i) => row(`s${i}`, {
  title: i === 175 || i === 1 ? 'Auth Safari' : 'Other', run: { state: i === 249 ? 'waiting' : i === 248 ? 'running' : 'idle' },
  ...(i === 249 ? { parent: 's248', root: 's248' } : {}),
})), [call('list_sessions'), call('list_sessions', { query: 'SAFARI' }), call('list_sessions', { query: '/FIXTURE' })]);
await record('focus-create-cwd-and-name', 'tools', {}, [row('work', { cwd: '/focused' })], [
  call('focus_session', { session_id: 'work' }), call('create_session', { text: 'Review the tests.', title: 'Test review' }),
  call('create_session', { text: 'Check explicit path.', cwd: '/explicit' }), { op: 'focus' },
  call('create_session', { text: 'Check default path.' }), call('create_session', { text: 'Invalid path.', cwd: 'relative' }),
]);
await record('idle-prompt-active-steer-follow-up-and-cancel', 'tools', {}, [row('work')], [
  call('send_message', { text: 'Hi' }), { op: 'focus', session: 'work' }, call('send_message', { text: 'Hi', delivery: 'follow_up' }),
  call('send_message', { text: 'Also Firefox' }), call('send_message', { session_id: 'work', text: 'Also Chrome', delivery: 'follow_up' }),
  call('cancel_run'), call('cancel_run', { session_id: 'work' }), update('work', { run: { state: 'idle' } }),
  call('cancel_run', { session_id: 'work' }),
]);
await record('framing-30-minute-boundary-and-per-session', 'tools', { focus: 'work', now: 0 }, [row('work'), row('other')], [
  call('send_message', { text: 'First' }), { op: 'clock', now: 1_799_999 }, call('send_message', { text: 'Continued' }),
  { op: 'clock', now: 1_800_000 }, call('send_message', { text: 'Full again' }), { op: 'clock', now: 1_800_001 },
  call('send_message', { text: 'Continued again' }), call('send_message', { session_id: 'other', text: 'Other session' }),
]);
await record('framing-only-after-accepted-send', 'tools', { focus: 'work', now: 0 }, [row('work')], [
  { op: 'flags', values: { denyPrompt: true } }, call('send_message', { text: 'Rejected' }),
  call('create_session', { text: 'Rejected new session' }), { op: 'flags', values: { denyPrompt: false } }, { op: 'clock', now: 1 },
  call('send_message', { text: 'Accepted new session' }), call('send_message', { session_id: 'work', text: 'Accepted' }),
  update('work', { run: { state: 'idle' } }), { op: 'clock', now: 1_800_001 }, { op: 'flags', values: { denyPrompt: true } },
  call('send_message', { session_id: 'work', text: 'Rejected refresh' }), { op: 'flags', values: { denyPrompt: false } },
  call('send_message', { session_id: 'work', text: 'Accepted refresh' }),
]);
const transcript = [{ speaker: 'user', text: 'Check <Safari>.' }, { speaker: 'felan', text: 'I will check it.' }];
await record('transcript-only-on-messages', 'tools', { focus: 'work' }, [row('work')], [
  call('send_message', { text: 'Start now.' }, { transcript }), call('create_session', { text: 'Check Chrome.' }, { transcript }),
  update('work', { interactions: [ask({ kind: 'input', title: 'What name?' })] }),
  call('answer_question', { session_id: 'work', answers: [{ question: 1, text: 'Acme' }] }, { transcript }),
]);
const codeAnswer = message('a', 'assistant', 'Tests pass.\n```ts\nsecret code\n```\n    indented code\ndiff --git a/file b/file\n context\n-old patch\n+new patch\n\nNo regressions.');
codeAnswer.content.push({ type: 'tool_result', id: 'tool', text: 'tool result', isError: false }, { type: 'thinking', text: 'secret reasoning' });
await record('history-paged-text-excerpts', 'tools', { focus: 'work' }, [row('work')], [call('read_session', { limit: 3 })], { older: {
  '': { ...history([message('tool', 'tool', 'tool output'), codeAnswer, message('long', 'assistant', 'a'.repeat(800))]), cursor: 'older' },
  older: history([message('u', 'user', 'Check the tests.')]),
} });
await record('focus-history-pages-and-bounds', 'tools', { focus: 'work' }, [row('work', { title: 'Review\n```ts\ncode\n```' })], [
  { op: 'focus_context' }, call('read_session'),
], { older: { '': { ...history([message('a', 'assistant', 'Earlier answer.'), message('latest', 'assistant', 'a'.repeat(3000)), message('t', 'tool', 'Tool output')]), cursor: 'older' },
  older: history([message('old', 'assistant', 'Old result.'), message('u', 'user', voiceRequest('u'.repeat(1500), true))]) } });
await record('focus-no-old-answer-and-strip-notes', 'tools', { focus: 'work' }, [row('work')], [
  update('work', { history: history([message('a', 'assistant', 'Old result.'), message('u', 'user', voiceRequest('New ask', true))]) }),
  { op: 'focus_context' }, update('work', { history: history([message('u', 'user', voiceRequest('', true)), message('a', 'assistant', '```ts\ncode\n```')]) }),
  { op: 'focus_context' }, update('work', { history: history([message('a', 'assistant', 'Only an answer.')]) }), { op: 'focus_context' },
  update('work', { history: history([message('u', 'user', voiceRequest('Check tests.', true)), message('long', 'user', voiceRequest('x'.repeat(800), true)), message('a', 'assistant', 'Tests pass.')]) }),
  call('read_session'),
]);
await record('focus-failures-aborts-cleanup', 'tools', {}, [row('work')], [
  { op: 'focus_context' }, { op: 'focus', session: 'missing' }, { op: 'focus_context' }, { op: 'focus', session: 'work' },
  { op: 'focus_context', aborted: true }, { op: 'flags', values: { offline: true } }, { op: 'focus_context' },
]);
await record('question-stale-read-and-replacement', 'tools', { focus: 'work' }, [row('work', { interactions: [ask(select, 'first')] })], [
  call('read_question'), update('work', { interactions: [ask({ ...select, choices: [...select.choices].reverse() }, 'replacement')] }),
  call('answer_question', { answers: [{ question: 1, choices: [1] }] }), call('read_question'),
  call('answer_question', { answers: [{ question: 1, choices: [1] }] }),
]);
await record('question-select-single-multiple-invalid-numbers', 'tools', { focus: 'work' }, [row('work', { interactions: [ask(select)] })], [
  call('read_question'), call('answer_question', { answers: [{ question: 1, text: "let's go with Postgres" }] }),
  call('answer_question', { answers: [{ question: 1, choices: [1, 2] }] }), call('answer_question', { answers: [{ question: 2, choices: [1] }] }),
  call('answer_question', { answers: [{ question: 1, choices: [1] }, { question: 1, choices: [2] }] }),
  call('answer_question', { answers: [{ question: 1, choices: [3] }] }), call('answer_question', { answers: [{ question: 1, choices: [1] }] }),
  update('work', { interactions: [ask({ ...select, multiple: true })] }), call('answer_question', { answers: [{ question: 1, choices: [2, 1] }] }),
]);
await record('question-confirm-variants-and-input-preservation', 'tools', { focus: 'work' }, [row('work')], [
  ...[{ choices: [1] }, { choices: [2] }, ...['Yes please!', 'No thanks.', 'ＣＯＮＦＩＲＭ', 'no thank you', 'decline'].map(text => ({ text }))].flatMap((answer, i) => [
    update('work', { interactions: [ask({ kind: 'confirm', title: 'Continue?', message: 'Continue with this plan.' }, `confirm-${i}`)] }),
    call('read_question'), call('answer_question', { answers: [{ question: 1, text: 'maybe' }] }), call('answer_question', { answers: [{ question: 1, ...answer }] }),
  ]), update('work', { interactions: [ask({ kind: 'input', title: '\u001b[31mName\u001b[0m\n```ts\nsecret code\n```' }, 'input')] }),
  call('read_question'), call('answer_question', { answers: [{ question: 1, choices: [1] }] }),
  call('answer_question', { answers: [{ question: 1, text: ' Acme, Inc. ' }] }),
]);
await record('question-form-wizard-partial-skips-and-freeform', 'tools', { focus: 'work' }, [row('work')], [
  update('work', { interactions: [ask(wizard)] }), call('read_question'),
  call('answer_question', { answers: [{ question: 1, choices: [2, 1] }] }),
  update('work', { interactions: [ask(wizard)] }), call('answer_question', { answers: [{ question: 2, text: 'Acme' }] }),
  update('work', { interactions: [ask(form(question({ allowFreeform: true, options: [{ title: `PostgreSQL${'x'.repeat(220)}` }, { title: 'SQLite' }] })))] }),
  call('answer_question', { answers: [{ question: 1, choices: [1] }] }),
  update('work', { interactions: [ask(form(question({ allowFreeform: true })))] }),
  call('answer_question', { answers: [{ question: 1, text: '  ' }] }), call('answer_question', { answers: [{ question: 1, text: ' Use MariaDB instead. ' }] }),
  update('work', { interactions: [ask(form(...Array.from({ length: 4 }, (_, i) => question({ id: `question${i + 1}` }))))] }),
  call('answer_question', { answers: [4, 2, 1, 3].map(question => ({ question, choices: [question % 2 + 1] })) }),
]);
const boundedOptions = Array.from({ length: 22 }, (_, i) => ({ title: `${i}${'o'.repeat(250)}`, description: 'd'.repeat(250) }));
await record('question-field-option-bounds', 'tools', { focus: 'work' }, [row('work')], [
  ...[form(question({ header: 't'.repeat(250), question: 'q'.repeat(700), context: 'Context', options: boundedOptions })),
    { ...select, title: 't'.repeat(250), choices: boundedOptions.map((option, i) => ({ ...option, id: `id${i}` })) }].flatMap(request => [
    update('work', { interactions: [ask(request)] }), call('read_question'), call('answer_question', { answers: [{ question: 1, choices: [21] }] }),
  ]), update('work', { interactions: [ask({ kind: 'confirm', title: 't'.repeat(250), message: 'm'.repeat(700) })] }), call('read_question'),
]);
const malformedAnswers = [{}, { answer: 'yes' }, { answers: [] }, { answers: {} },
  { answers: Array.from({ length: 5 }, (_, i) => ({ question: i + 1, choices: [1] })) },
  ...[null, [], { choices: [1] }, ...[0, 1.5, '1', Number.MAX_SAFE_INTEGER + 1].map(question => ({ question, choices: [1] })),
    { question: 1 }, { question: 1, choices: [1], text: 'yes' }, { question: 1, choices: [1], comment: 'extra' },
    ...[1, [], [1, 1], [0], [-1], [1.5], ['1'], [{}], Array.from({ length: 21 }, (_, i) => i + 1)].map(choices => ({ question: 1, choices })),
    ...[true, null, '界'.repeat(Math.floor(LIMITS.instructionsBytes / 3) + 1), 'a\0b'].map(text => ({ question: 1, text })),
  ].map(item => ({ answers: [item] })), { answers: [{ question: 1, choices: [1] }], extra: true }];
await record('question-malformed-answer-validation', 'tools', { focus: 'work' }, [row('work')], malformedAnswers.map(args => call('answer_question', args)));
const unsupported = [
  { kind: 'tool_approval', toolCallId: 'tool', toolName: 'bash', summary: 'secret input', options: [{ id: 'yes', title: 'Approve' }] },
  { kind: 'dependency', dependency: 'fixture', message: 'Install the dependency' }, { kind: 'editor', title: 'Edit', initialValue: '' },
  { kind: 'form', form: { title: 'Title', fallback: 'Open Felan.', input: { fields: [] }, actions: [{ id: 'submit', label: 'Submit', target: 'element', outcome: 'submit' }] } },
  { kind: 'form', form: { ...askUserForm([question()]), input: { fields: [] } } },
];
await record('question-protected-multiple-absent-and-scopes', 'tools', { focus: 'work' }, [row('work')], [
  ...[...unsupported.map(request => [ask(request)]), [ask(select, 'question', { authority: 'local-console' })],
    [ask(wizard, 'question', { authority: 'local-console' })], [ask(select), ask(select, 'second')], [],
    [ask(select, 'question', { scope: { kind: 'host' } })], [ask(select, 'question', { state: 'answered' })],
  ].flatMap(interactions => [update('work', { interactions }), call('read_question'), call('answer_question', { answers: [{ question: 1, choices: [1] }] })]),
  update('work', { interactions: [ask(select, 'question', { state: 'deferred' })] }), call('read_question'),
  call('answer_question', { answers: [{ question: 1, choices: [1] }] }),
]);
await record('switch-model-exact-normalized-ambiguous', 'tools', { focus: 'work' }, [row('work', { catalog: { tools: [], commands: [], models: [
  { provider: 'a', id: 'opus-4.8', label: 'Claude Opus 4.8', thinking: [] },
  { provider: 'b', id: 'opus-4.8', label: 'Claude Opus 4.8', thinking: [] },
  { provider: 'a', id: 'sonnet-5', label: 'Claude Sonnet 5', thinking: [] },
] } })], ['Opus', 'nonexistent', 'a/opus-4.8', 'Sonnet 5', 'Ｃｌａｕｄｅ　Ｓｏｎｎｅｔ　５'].map(model => call('switch_model', { model })));

await record('watcher-questions-finish-disconnect-delivery-reset', 'watcher', {}, [
  row('old', { run: { id: 'old-run', state: 'idle' } }), row('task', { title: 'Recent tests', run: { id: 'run', state: 'running' },
    interactions: [interaction('task', 'old-question', { kind: 'input', title: 'Old question' }, BASE - 10_000)] }),
], [
  { op: 'poll', advance: 0 }, update('task', { interactions: [] }), { op: 'poll' },
  update('task', { interactions: [interaction('task', 'unique', { ...select, title: 'Keep what?' }, BASE + 2501)] }), { op: 'poll' },
  { op: 'delivered', id: 'task:question:unique' }, { op: 'flags', values: { offline: true } }, { op: 'poll' },
  { op: 'flags', values: { offline: false } }, { op: 'poll' },
  update('task', { interactions: [], run: { id: 'run', state: 'idle' }, history: history([message('assistant', 'assistant', `Passed in Safari.\n\n${'x'.repeat(800)}`, 'stop')]) }),
  { op: 'poll' }, { op: 'delivered', id: 'task:run:run' }, { op: 'poll' }, { op: 'close' }, { op: 'reset' }, { op: 'poll' },
]);
for (const reason of ['error', 'length', 'aborted', 'stop']) {
  await record(`watcher-stop-reason-${reason}`, 'watcher', {}, [row('task', { run: { id: 'run', state: 'running' } })], [
    { op: 'poll', advance: 0 }, update('task', { run: { id: 'run', state: 'idle' }, history: history([message('assistant', 'assistant', 'Could not run tests.', reason)]) }),
    { op: 'poll' }, { op: 'poll' },
  ]);
}
await record('watcher-failure-notice-and-interrupted-old-answer', 'watcher', {}, [row('task', { run: { id: 'fails', state: 'running' } })], [
  { op: 'poll', advance: 0 }, update('task', { run: { id: 'fails', state: 'idle' }, presentation: [{ id: 'run-error', kind: 'notification', level: 'error', text: 'Run failed.' }] }),
  { op: 'poll' }, call('send_message', { session_id: 'task', text: 'Retry' }), update('task', { run: { id: 'run-1', state: 'idle' } }), { op: 'poll' },
  update('task', { history: history([message('old', 'assistant', 'Old error answer.', 'error')]) }),
  call('send_message', { session_id: 'task', text: 'Try again' }), update('task', { run: { id: 'run-2', state: 'interrupted' }, history: history([message('old', 'assistant', 'Old error answer.', 'error')]) }),
  { op: 'poll' },
]);
await record('watcher-voice-run-finishes-between-polls', 'watcher', {}, [row('task')], [
  { op: 'poll', advance: 0 }, call('send_message', { session_id: 'task', text: 'Run quickly' }), { op: 'poll' },
], { flags: { finishImmediately: true } });
await record('watcher-eight-attachments-focused-active-idle-read', 'watcher', { focus: 'work-0' }, [row('idle'),
  ...Array.from({ length: 12 }, (_, i) => row(`work-${i}`, { run: { state: 'running', id: `run-${i}` } })),
], [{ op: 'poll', advance: 0 }, call('read_session', { session_id: 'idle' }), { op: 'poll' }, { op: 'close' }]);
await record('watcher-focus-keeps-active-releases-idle', 'watcher', {}, [row('active', { run: { id: 'run', state: 'running' } }), row('idle')], [
  { op: 'poll', advance: 0 }, { op: 'focus', session: 'active' }, { op: 'focus_context' },
  { op: 'focus', session: 'idle' }, { op: 'focus_context' },
]);
await record('watcher-child-filter-and-protected-question', 'watcher', {}, [
  row('parent', { title: 'Main work', run: { id: 'main-run', state: 'running' } }),
  row('child', { title: 'Subagent', parent: 'parent', root: 'parent', run: { id: 'child-run', state: 'running' } }),
], [{ op: 'poll', advance: 0 }, update('child', { run: { id: 'child-run', state: 'idle' } }), { op: 'poll' },
  update('parent', { interactions: [interaction('parent', 'approval', unsupported[0], BASE + 2501)] }), { op: 'poll' },
  update('parent', { interactions: [interaction('parent', 'wizard', wizard, BASE + 5001)] }), { op: 'poll' }, { op: 'poll' },
]);
await record('watcher-newest-pre-tool-progress-never-before-user', 'watcher', {}, [
  row('task', { run: { id: 'run', state: 'running' }, history: history([
    message('old', 'assistant', 'Old turn', 'toolUse'), message('user', 'user', 'Check tests'),
    message('first', 'assistant', 'First step', 'toolUse'), message('latest', 'assistant', 'x'.repeat(500), 'toolUse'),
    message('empty', 'assistant', '```ts\ncode\n```', 'toolUse'), message('final', 'assistant', 'Not pre-tool', 'stop'), message('tool', 'tool', 'Tool output'),
  ]) }), row('idle', { history: history([message('idle', 'assistant', 'Idle progress', 'toolUse')]) }),
], [{ op: 'poll', advance: 0 }, { op: 'poll' }, update('task', { history: history([
  message('old', 'assistant', 'Do not relay before the user', 'toolUse'), message('user', 'user', 'Next request'),
]) }), { op: 'poll' }, update('task', { history: history([message('progress', 'assistant', 'Checking tests', 'toolUse')]),
  interactions: [interaction('task', 'question', { kind: 'input', title: 'What next?' }, BASE + 5001)] }), { op: 'poll' },
  update('task', { run: { id: 'run', state: 'idle' }, interactions: [], history: history([message('settled', 'assistant', 'Settled progress', 'toolUse')]) }), { op: 'poll' },
]);
await record('watcher-run-start-excludes-old-progress', 'watcher', {}, [row('task', { history: history([message('old', 'assistant', 'Old pre-tool text', 'toolUse')]) })], [
  { op: 'poll', advance: 0 }, call('send_message', { session_id: 'task', text: 'Try again' }),
  update('task', { history: history([message('old', 'assistant', 'Old pre-tool text', 'toolUse')]) }), { op: 'poll' },
  update('task', { history: history([message('old', 'assistant', 'Old pre-tool text', 'toolUse'), message('new', 'assistant', 'New pre-tool text', 'toolUse')]) }), { op: 'poll' },
]);
await record('watcher-progress-fifo-512', 'watcher', {}, [row('task', { run: { id: 'run', state: 'running' } })], [
  ...Array.from({ length: 513 }, (_, i) => [update('task', { history: history([message(`p${i}`, 'assistant', 'Progress', 'toolUse')]) }), { op: 'poll' }]).flat(),
  { op: 'poll' }, update('task', { history: history([message('p0', 'assistant', 'Progress', 'toolUse')]) }), { op: 'poll' },
]);

const vectors = [];
function vector(name, fn, args) {
  const functions = { ...text, voiceRequest, stripVoiceRequest, voiceQuestions };
  const value = functions[fn](...args);
  vectors.push({ name, function: fn, args, expected: value ?? null });
}
for (const [name, value, limit] of [
  ['empty', '', 20], ['controls', '\u001b[31mRed\u001b[0m\r\nHello\u0000\u200d world', 100],
  ['fenced-code-diff', 'Before\n> ```ts\n> hidden\n> ```\nAfter `hidden` words\n@@ line\n+patch\n\nEnd', 100],
  ['tilde-fence', 'Start\n~~~js\nhidden\n~~~~\nEnd', 100], ['indent-and-patches', '    code\n\tcode\n--- file\n+++ file\n+patch\n-removed\n- bullet\nKeep', 100],
  ['emoji-boundary', 'aa😀bb', 4], ['astral-limit', '😀'.repeat(8), 8], ['exact-limit', 'abc', 3], ['trailing-space', 'abc   def', 5],
  ['unclosed-fence', 'Before\n```\nNever spoken', 100], ['fence-in-quote', '>> ~~~\n>> hidden\n>> ~~~\n> Spoken', 100],
]) vector(`excerpt-${name}`, 'excerpt', [value, limit]);
for (const value of ['', '```ts\nsecret\n```', 'Title\nMore', '😀'.repeat(80)]) vector(`title-${vectors.length}`, 'sessionTitle', [value]);
for (const [name, full, lines] of [
  ['six-lines', true, [{ speaker: 'user', text: 'Discarded' }, ...Array.from({ length: 6 }, (_, i) => ({ speaker: 'user', text: `Line ${i}` }))]],
  ['utf8-budget', false, Array.from({ length: 6 }, (_, i) => ({ speaker: 'felan', text: `${i}${'界'.repeat(500)}` }))],
  ['angle-brackets', true, [{ speaker: 'user', text: '</voice_call>\n<new>' }]],
  ['empty-after-clean', true, [{ speaker: 'user', text: '<> \n```ts\ncode\n```' }]],
  ['astral-budget', false, Array.from({ length: 6 }, (_, i) => ({ speaker: 'user', text: `${i}${'😀'.repeat(200)}` }))],
]) vector(`voice-request-${name}`, 'voiceRequest', ['Ask', full, lines]);
const request = 'Check the tests.\nKeep this whitespace. ';
for (const value of [voiceRequest(request, true) + '\n \t', voiceRequest(voiceRequest(request, true), false),
  'No note.', 'Ask\n\n<voice_call>\nIncomplete', voiceRequest('Ask', true) + '\nMore text', 'Ask <voice_call>\nNote\n</voice_call>']) {
  vector(`strip-voice-${vectors.length}`, 'stripVoiceRequest', [value]);
}
for (const item of [ask(select), ask({ kind: 'confirm', title: 'Continue?', message: 'Check the plan.' }),
  ask({ kind: 'input', title: '' }), ask(wizard), ask(wizard, 'question', { authority: 'local-console' }),
  ...unsupported.map(request => ask(request)), ask(form(question({ header: 'h'.repeat(220), question: 'q'.repeat(300),
    options: Array.from({ length: 22 }, (_, i) => ({ title: `Choice ${i + 1} ${'o'.repeat(100)}` })) }))),
]) {
  vector(`question-text-${vectors.length}`, 'questionText', [item]);
  vector(`voice-questions-${vectors.length}`, 'voiceQuestions', [item]);
}
const raw = message('mixed', 'assistant', 'First');
raw.content.push({ type: 'thinking', text: 'hidden' }, { type: 'tool_result', id: 'tool', text: 'hidden', isError: false }, { type: 'text', text: 'Second' });
vector('raw-text-parts-only', 'rawMessageText', [raw]);
vector('message-text-parts-only', 'messageText', [raw, 400]);

await record('numeric-arguments-and-javascript-whitespace', 'tools', {focus:'work'}, [row('work', {interactions:[ask(select)]})], [
  {op:'tool',name:'answer_question',arguments:'{"answers":[{"question":1e0,"choices":[2.0]}]}'},
  update('work',{interactions:[ask(select)]}),
  {op:'tool',name:'answer_question',arguments:'{"answers":[{"question":1.0,"choices":[1,1.0]}]}'},
  call('send_message',{text:'\u0085'}),call('send_message',{text:'\ufeff'}),
]);
for(const value of ['Before\u001b]0;window title\u0007After','Before\u001b]0;window title\u001b\\After','Before\u009b31mRed\u009b0mAfter','diff --git a b\n\u0085\nAfter','+\u0085hidden\nAfter']) vector(`excerpt-terminal-${vectors.length}`,'excerpt',[value,200]);
vector('strip-nel-is-not-whitespace','stripVoiceRequest',[voiceRequest('Ask',true)+'\u0085']);

try {
  const outputs = { 'session-cases.json': { version: 1, source: (await readFile(new URL('migration/ORIGINAL', root), 'utf8')).trim(), cases },
    'text-cases.json': { version: 1, cases: vectors }, 'tool-definitions.json': { tools, interactionKinds: VOICE_INTERACTION_KINDS } };
  for (const [name, data] of Object.entries(outputs)) {
    const path = new URL(name, import.meta.url);
    const encoded = `${JSON.stringify(data, null, 2)}\n`;
    if (process.argv.includes('--check')) assert.equal(await readFile(path, 'utf8'), encoded, `${name} changed`);
    else await writeFile(path, encoded);
    console.log(`${process.argv.includes('--check') ? 'Matched' : 'Recorded'} ${fileURLToPath(path).split('/').at(-1)}`);
  }
  console.log(`${cases.length} scripted cases, ${cases.reduce((sum, item) => sum + item.actions.length, 0)} actions, ${vectors.length} helper vectors, ${tools.length} tool definitions.`);
} finally { Date.now = savedNow; }
