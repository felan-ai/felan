import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { Delegations } from '../../../original/apps/felan/dist/voice/engine/delegation.js';

assert.equal(process.versions.node, '22.23.4');

const toolNames = ['list_sessions', 'read_session', 'create_session', 'send_message', 'read_question',
  'answer_question', 'cancel_run', 'switch_model', 'focus_session'];
const tools = toolNames.map(name => ({ type: 'function', name, description: name, parameters: { type: 'object' } }));
const message = text => ({ type: 'message', text });
const call = (callId, name = 'list_sessions', args = '{}') => ({ type: 'function_call', callId, name, arguments: args });
const done = { output: [message('Done.')] };
const defaults = { request: { id: 'delegation-1', text: 'Read my session', deadline: 60_000 }, provider: 'test-provider',
  instructions: 'Treat the transcript as call context, not session status.', memory: [],
  transcript: [{ speaker: 'user', text: 'Please check auth' }],
  focus: 'sess-1', snapshot: [{ session: 'sess-1', title: 'auth-flow', state: 'working' }] };
const cases = [];
const add = (name, value = {}) => cases.push({ name, ...structuredClone(defaults), routes: [done], toolReplies: [], steps: [], ...value });
const toolCase = (name, tool, output, extra = {}) => add(name, { routes: [{ output: [tool] }, done], toolReplies: [output], ...extra });
add('plain answer');
add('joins trimmed nonempty messages', { routes: [{ output: [message('  First. '), message(' \n '), message('\uFEFFSecond.\u00A0')] }] });
add('empty output', { routes: [{ output: [] }] });
add('blank messages', { routes: [{ output: [message(' \t\n\uFEFF ')] }] });
add('UTF-8 answer boundary', { routes: [{ output: [message('a'.repeat(499) + '🧪' + 'é'.repeat(2_000))] }] });
add('ECMAScript trim preserves next-line control', { routes: [{ output: [message('\u0085answer\u0085')] }] });
add('broker diagnostics remain private', { routes: [{ reject: 'secret-provider-diagnostic\nprivate endpoint' }] });
add('memory becomes user and assistant messages', { memory: Array.from({ length: 4 }, (_, i) => ({ user: `Request ${i}`, assistant: `Reply ${i}` })) });
add('multiple routing steps', { routes: [{ output: [message('Not a final reply.'), call('list'), call('send', 'send_message', '{"session_id":"sess-1","delivery":"steer"}')] },
  { output: [call('read', 'read_session')] }, { output: [message('The session is testing auth in Safari.')] }], toolReplies: ['{"count":1}', '{}', '{"error":"missing"}'] });
add('refreshes instructions after actions and transcript before each tool', { liveContext: true,
  routes: [{ output: [call('list'), call('read', 'read_session')] }, { output: [call('send', 'send_message')] }, done],
  toolReplies: ['{}', '{}', '{}'], transcriptUpdates: [defaults.transcript,
    [...defaults.transcript, { speaker: 'user', text: 'Read the details too' }],
    [...defaults.transcript, { speaker: 'user', text: 'Now send the follow-up' }]] });
toolCase('unknown tool', call('unknown', 'not_a_tool'), '{}');
for (const name of toolNames) {
  toolCase(`caption ${name} success`, call('c', name), '{}');
  toolCase(`caption ${name} failure`, call('c', name), '{"error":"missing"}');
}
for (const name of ['create_session', 'send_message', 'answer_question']) {
  toolCase(`started work ${name}`, call('c', name), '{"session_id":"sess-2"}');
  toolCase(`error key prevents started work ${name}`, call('c', name), '{"error":null,"session_id":"sess-2"}');
}
toolCase('empty session ID still marks work started', call('c', 'create_session'), '{"session_id":""}');
toolCase('result delivery overrides arguments', call('c', 'send_message', '{"delivery":"steer"}'), '{"delivery":"follow_up","session_id":"sess-1"}');
toolCase('null result delivery falls back to arguments', call('c', 'send_message', '{"delivery":"follow_up"}'), '{"delivery":null}');
toolCase('idle default delivery', call('c', 'send_message'), '{}', { snapshot: [{ session: 'sess-1', title: 'idle-work', state: 'idle' }] });
toolCase('empty delivery does not use working default', call('c', 'send_message', '{"delivery":""}'), '{}');
toolCase('explicit target overrides focus', call('c', 'read_session', '{"session_id":"sess-2"}'), '{}', { snapshot: [defaults.snapshot[0], { session: 'sess-2', title: 'billing', state: 'idle' }] });
toolCase('invalid target falls back to focus', call('c', 'read_session', '{"session_id":"bad id"}'), '{}');
toolCase('missing target caption', call('c', 'read_session'), '{}', { focus: null, snapshot: [] });
toolCase('sanitizes target title before execution', call('c', 'read_session'), '{}', { snapshot: [{ session: 'sess-1', title: '  auth\u001b[31m\n\u202e\u2028\u0085flow  ', state: 'working' }] });
toolCase('caps target title at UTF-16 boundary', call('c', 'read_session'), '{}', { snapshot: [{ session: 'sess-1', title: '🧪'.repeat(40) + 'tail', state: 'working' }] });
toolCase('blank title uses generic target', call('c', 'read_session'), '{}', { snapshot: [{ session: 'sess-1', title: ' \n ', state: 'working' }] });
toolCase('malformed argument JSON', call('c', 'send_message', '{oops'), '{}');
toolCase('array argument JSON', call('c', 'read_session', '[]'), '{}');
toolCase('malformed result JSON', call('c', 'read_session'), '{oops');
toolCase('array result JSON', call('c', 'send_message'), '[]');
toolCase('truthy structured error', call('c', 'read_session'), '{"error":[]}');
toolCase('false error is a success caption', call('c', 'read_session'), '{"error":false}');
toolCase('rejecting tool becomes safe uncertain output', call('c', 'create_session'), { reject: 'private tool transport diagnostic' });
toolCase('nonstring tool output becomes safe uncertain output', call('c', 'create_session'), 42);
toolCase('null tool output becomes safe uncertain output', call('c', 'create_session'), null);
toolCase('tool output at byte limit', call('c'), 'x'.repeat(16_384));
toolCase('oversized tool output', call('c', 'create_session'), 'x'.repeat(16_385));
toolCase('oversized UTF-8 tool output', call('c', 'send_message'), '🧪'.repeat(4_097));
add('duplicate calls in one response execute once', { routes: [{ output: [call('same'), call('same')] }, done], toolReplies: ['{}'] });
add('duplicate call across responses fails without retry', { routes: [{ output: [call('same')] }, { output: [call('same', 'create_session')] }], toolReplies: ['{}'] });
add('duplicate and fresh calls across responses', { routes: [{ output: [call('same')] }, { output: [call('same'), call('fresh')] }, done], toolReplies: ['{}', '{}'] });
add('six routing steps', { routes: Array.from({ length: 6 }, (_, i) => ({ output: [call(`step-${i}`)] })), toolReplies: Array(6).fill('{}') });
add('input item limit rejects entire batch', { routes: [{ output: Array.from({ length: 16 }, (_, i) => call(`first-${i}`)) },
  { output: Array.from({ length: 16 }, (_, i) => call(`second-${i}`)) }], toolReplies: Array(16).fill('{}') });
add('input item limit counts duplicates before deduplication', { routes: [{ output: Array.from({ length: 32 }, () => call('same')) }] });
add('input just below item limit', { routes: [{ output: Array.from({ length: 31 }, (_, i) => call(`c-${i}`)) }, done], toolReplies: Array(31).fill('{}') });
add('expired enqueue deadline does not call broker', { now: 60_000 });
add('hung router stops at global deadline', { routes: [{ pending: 'router' }], steps: [{ wait: 'route:0' }, { advance: 59_999 }, { advance: 1 }] });
add('hung tool stops at tool deadline and ignores late result', { routes: [{ output: [call('slow')] }, done], toolReplies: [{ pending: 'tool' }],
  steps: [{ wait: 'tool:0' }, { advance: 29_999 }, { advance: 1 }, { wait: 'route:1' }, { resolve: 'tool', value: '{"late":true}' }] });
add('global deadline wins when tool and global expire together', { now: 30_000, routes: [{ output: [call('slow')] }], toolReplies: [{ pending: 'tool' }],
  steps: [{ wait: 'tool:0' }, { advance: 30_000 }] });
add('global deadline preserves earlier started work', { routes: [{ output: [call('start', 'create_session')] }, { pending: 'router' }], toolReplies: ['{"session_id":"sess-2"}'],
  steps: [{ wait: 'route:1' }, { advance: 60_000 }] });
add('lifetime cancellation aborts hung router', { routes: [{ pending: 'router' }], steps: [{ wait: 'route:0' }, { cancel: true }] });
add('lifetime cancellation aborts hung tool', { routes: [{ output: [call('slow')] }], toolReplies: [{ pending: 'tool' }],
  steps: [{ wait: 'tool:0' }, { cancel: true }] });

async function record(script) {
  let now = script.now ?? 0;
  let nextTimer = 0;
  const timers = new Map();
  const entered = new Map();
  const pending = new Map();
  const lifetime = new AbortController();
  const routes = [], executions = [], effects = [], routeSignals = [];
  const barrier = name => {
    if (!entered.has(name)) entered.set(name, Promise.withResolvers());
    return entered.get(name);
  };
  const reply = async value => {
    if (value && typeof value === 'object' && 'reject' in value) throw new Error(value.reject);
    if (value && typeof value === 'object' && 'pending' in value) {
      const deferred = Promise.withResolvers();
      pending.set(value.pending, deferred);
      return deferred.promise;
    }
    return value;
  };
  const sessions = {
    tools, focus: () => script.focus, snapshot: () => script.snapshot,
    execute: async (call, signal, transcript) => {
      const i = executions.length;
      executions.push({ call, transcript, signal });
      const answer = reply(i < script.toolReplies.length ? script.toolReplies[i] : '{}');
      barrier(`tool:${i}`).resolve();
      return answer;
    },
  };
  const worker = new Delegations({
    broker: { route: async (request, signal) => {
      const i = routes.length;
      routes.push(structuredClone(request));
      routeSignals.push(signal);
      const answer = reply(script.routes[i] ?? done);
      barrier(`route:${i}`).resolve();
      return answer;
    } },
    provider: script.provider, sessions,
    timers: {
      setTimeout: (callback, delay) => {
        const id = ++nextTimer;
        timers.set(id, { callback, at: now + delay });
        return id;
      },
      clearTimeout: id => timers.delete(id),
    },
    now: () => now, signal: lifetime.signal, memory: structuredClone(script.memory),
    instructions: () => script.liveContext
      ? `${script.instructions}\nActions: ${JSON.stringify(effects.filter(effect => effect.type === 'action').map(effect => effect.text))}`
      : script.instructions,
    transcript: () => script.transcriptUpdates?.[executions.length] ?? script.transcript,
    started: (id, session) => effects.push({ type: 'started', id, session }),
    action: text => effects.push({ type: 'action', text }),
  });
  const request = { ...script.request, startedWork: false };
  const result = worker.answer(request);
  for (const step of script.steps) {
    if ('wait' in step) await barrier(step.wait).promise;
    if ('advance' in step) {
      now += step.advance;
      const due = [...timers].filter(([, timer]) => timer.at <= now).sort((a, b) => a[1].at - b[1].at || a[0] - b[0]);
      for (const [id, timer] of due) if (timers.delete(id)) timer.callback();
    }
    if ('resolve' in step) {
      assert(pending.has(step.resolve), `${script.name}: missing pending ${step.resolve}`);
      pending.get(step.resolve).resolve(step.value);
    }
    if (step.cancel) lifetime.abort();
  }
  const text = await result;
  assert.equal(timers.size, 0, `${script.name}: timer leak`);
  return { answer: { text, startedWork: request.startedWork }, effects, routes,
    executions: executions.map(({ call, transcript, signal }) => ({ call, transcript, cancelled: signal.aborted })),
    brokerCancelled: routeSignals.map(signal => signal.aborted) };
}

const fixture = { original: (await readFile(new URL('../../../migration/ORIGINAL', import.meta.url), 'utf8')).trim(),
  node: process.versions.node, tools, cases: [] };
for (const script of cases) fixture.cases.push({ ...script, expected: await record(script) });
const text = `${JSON.stringify(fixture, null, 2)}\n`;
const destination = new URL('../fixtures/delegation.json', import.meta.url);
if (process.argv.includes('--check')) assert.equal(await readFile(destination, 'utf8'), text);
else await writeFile(destination, text);
console.log(`${fixture.cases.length} original delegation cases ${process.argv.includes('--check') ? 'reproduced' : 'recorded'}`);
