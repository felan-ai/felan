import { thought } from '../../tools/acp-compare/thoughts.mjs';

const request = (id, method, params) => ({ send: { id, method, params } });
const reply = (id, result) => ({ reply: { id, result } });
const response = (id, extra) => ({ wait: { id, ...extra } });
const ok = id => response(id, { result: {} });
const error = id => response(id, { error: {} });
const notify = (method, params) => ({ send: { method, params } });
const ref = name => ({ $ref: name });
const session = ref('session');
const text = text => ({ type: 'text', text });
const sessionParams = { cwd: '${work}', mcpServers: [] };
const initialize = (clientCapabilities = {}, protocolVersion = 1) => [
  request(1, 'initialize', { protocolVersion, clientCapabilities }), ok(1),
];
const create = (id = 2, key = 'session', params = {}) => [
  request(id, 'session/new', { ...sessionParams, ...params }), { ...ok(id), save: { [key]: 'result.sessionId' } },
];
const close = (id = 9, sessionId = session) => [request(id, 'session/close', { sessionId }), ok(id)];
const ask = (prompt, id = 3, sessionId = session) => request(id, 'session/prompt', { sessionId, prompt });
const update = (kind, more) => ({ wait: { method: 'session/update', params: { update: { sessionUpdate: kind, ...more } } } });
const end = (reason = 'end_turn', id = 3) => response(id, { result: { stopReason: reason } });
const answer = (value = 'Fixture reply.', more) => ({ parts: [{ text: value }], ...more });
const simple = (steps, provider, extra) => ({ steps: [...initialize(), ...create(), ...steps, ...close()], provider, ...extra });
const inSession = (steps, provider, extra) => ({ steps: [...initialize(), ...create(), ...steps], provider, ...extra });
const tool = (name, args) => ({ parts: [{ tool: name, id: 'tool_fixture', args }], finish: 'tool_calls' });
const permission = { wait: { method: 'session/request_permission' }, save: { permission: 'id', allow: 'params.options.0.optionId', deny: 'params.options.1.optionId' } };
const permAnswer = option => reply(ref('permission'), { outcome: option ? { outcome: 'selected', optionId: ref(option) } : { outcome: 'cancelled' } });
const elicit = { wait: { method: 'elicitation/create' }, save: { elicitation: 'id' } };
const form = (action, content) => reply(ref('elicitation'), { action, ...(content && { content }) });
const formSession = (steps, provider) => ({ steps: [...initialize(forms), ...create(), ...steps, ...close()], provider });
const loginChoice = { choose: 'Sign in with an API key' };
const fixtureKey = { choose: 'DiscreteStack' };
const forms = { elicitation: { form: {} } };
const promptError = prompt => simple([ask(prompt), error(3)]);
const unsupported = (method, params) => simple([request(3, method, params), error(3)]);

export const scenarios = {
  'initialize-default': { steps: initialize() },
  'initialize-newer-version': { steps: initialize({}, 99) },
  'initialize-terminal-auth': { steps: initialize({ auth: { terminal: true } }) },
  'initialize-legacy-terminal-auth': { steps: initialize({ _meta: { 'terminal-auth': true } }) },
  'initialize-file-terminal-form': { steps: initialize({ fs: { readTextFile: true, writeTextFile: true }, terminal: true, ...forms }) },
  'unknown-method': { steps: [...initialize(), request(2, 'missing/method', {}), error(2)] },
  'invalid-initialize': { steps: [request(1, 'initialize', { protocolVersion: 'invalid' }), error(1)] },
  'authenticate-unsupported': { steps: [...initialize({ auth: { terminal: true } }), request(2, 'authenticate', { methodId: 'felan-terminal-login' }), error(2)] },
  'new-and-close': simple([]),
  'new-bad-cwd': { steps: [...initialize(), request(2, 'session/new', { ...sessionParams, cwd: 'relative' }), error(2)] },
  'new-missing-mcp-servers': { steps: [...initialize(), request(2, 'session/new', { cwd: '${work}' }), error(2)] },
  'new-additional-directories': { steps: [...initialize(), request(2, 'session/new', { ...sessionParams, additionalDirectories: ['${home}'] }), error(2)] },
  'new-with-mcp-descriptor': { steps: [
    ...initialize(), ...create(2, 'session', { mcpServers: [{ name: 'unused', command: '/usr/bin/false', args: [], env: [] }] }), ...close(),
  ] },
  'close-unknown-session': { steps: [...initialize(), request(2, 'session/close', { sessionId: 'missing' }), error(2)] },
  'prompt-unknown-session': { steps: [...initialize(), ask([text('Hello')], 2, 'missing'), error(2)] },
  'cancel-unknown-session': { steps: [...initialize(), notify('session/cancel', { sessionId: 'missing' }), request(2, 'missing/method', {}), error(2)] },
  'prompt-text': simple([ask([text('What color is the bicycle?')]), end()], [answer('Violet.')]),
  'prompt-unicode-and-blocks': simple([ask([text('  Read this.'), text('A violet bicycle. 🚲  ')]), end()], [answer('Unicode: 🚲 café')]),
  'prompt-empty': promptError([text(' \n\t ')]),
  'prompt-nul': promptError([text('violet\u0000bike')]),
  'prompt-image-rejected': promptError([{ type: 'image', data: 'aW1hZ2U=', mimeType: 'image/png' }]),
  'prompt-resource-block-rejected': promptError([{ type: 'resource', resource: { uri: 'file://${work}/fixture.txt', text: 'A violet bicycle.' } }]),
  'prompt-resource-link': simple([ask([text('Read the link.'), { type: 'resource_link', name: 'Bicycle note', uri: 'file://${work}/fixture.txt', description: 'A note', mimeType: 'text/plain' }]), end()], [answer('A reference.')]),
  'prompt-max-tokens': simple([ask([text('Continue')]), end('max_tokens')], [answer('The sentence was', { finish: 'length' })]),
  'stream-message': simple([
    ask([text('Reply in pieces.')]), update('agent_message_chunk', { content: { text: 'Violet' } }),
    { release: 'second' }, update('agent_message_chunk', { content: { text: ' bicycle.' } }), end(),
  ], [{ parts: [{ text: 'Violet' }, { text: ' bicycle.', after: 'second' }] }]),
  'stream-thought': simple([
    ask([text('Think briefly.')]), update('agent_thought_chunk', { content: { text: 'Consider ' } }),
    { release: 'continue-thought' }, update('agent_thought_chunk', { content: { text: 'violet.' } }),
    { release: 'answer' }, update('agent_message_chunk', { content: { text: 'Violet.' } }), end(),
  ], [{ parts: [thought('Consider '), thought('violet.', 'continue-thought'), { text: 'Violet.', after: 'answer' }] }], { thoughts: true }),
  'slash-tasks': simple([ask([text('/tasks')]), end()], [answer('Slash text received.')]),
  'slash-plan': simple([ask([text('/plan')]), end()], [answer('Plan text received.')]),
  'list-unsupported': unsupported('session/list', { cwd: '${work}' }),
  'set-model-unsupported': unsupported('session/set_model', { sessionId: session, modelId: 'm1/script' }),
  'set-mode-unsupported': unsupported('session/set_mode', { sessionId: session, modeId: 'plan' }),
  'set-config-option-unsupported': unsupported('session/set_config_option', { sessionId: session, configId: 'model', value: 'm1/script' }),
  'load-missing': { steps: [...initialize(), request(2, 'session/load', { ...sessionParams, sessionId: 'missing' }), error(2)] },
  'load-legacy': { legacy: 'insights-blue', steps: [
    ...initialize(), request(2, 'session/load', { ...sessionParams, sessionId: 'insights-blue' }),
    update('user_message_chunk'), update('agent_message_chunk'), ok(2), ...close(9, 'insights-blue'),
  ] },
  'load-active': simple([request(3, 'session/load', { ...sessionParams, sessionId: session }), error(3)]),
  'two-sessions': { steps: [
    ...initialize(), ...create(), ...create(3, 'second'),
    ask([text('First session.')], 4), end('end_turn', 4),
    ask([text('Second session.')], 5, ref('second')), end('end_turn', 5), ...close(6, ref('second')), ...close(7),
  ], provider: [answer('First reply', { startDelay: 100 }), answer('Second reply', { startDelay: 100 })] },
  'ask-user-form': formSession([
    ask([text('Ask which color.')]), elicit, update('tool_call_update', { status: 'in_progress' }), form('accept', { choice: 'submit' }), elicit, form('accept', { 'q1.text': 'violet' }), end(),
  ], [tool('ask_user', { question: 'Which color?' }), answer('Violet.', { startDelay: 100 })]),
  'ask-user-decline': formSession([
    ask([text('Ask which color.')]), elicit, update('tool_call_update', { status: 'in_progress' }), form('decline'), end(),
  ], [{ ...tool('ask_user', { question: 'Which color?' }), startDelay: 100 }, answer('No color chosen.', { startDelay: 100 })]),
  'task-list': simple([ask([text('List tasks.')]), update('tool_call'), end()], [
    tool('TaskList', {}), answer('There are no tasks.', { startDelay: 100 }),
  ]),
  'task-create': simple([ask([text('Create a task.')]), permission, { ...permAnswer('allow'), replyDelayMs: 100 }, end()], [
    { ...tool('TaskCreate', { title: 'Paint the violet bicycle' }), startDelay: 100 }, answer('Task created.', { startDelay: 100 }),
  ]),
  'login-cancel-menu': { login: 'pipe', steps: [{ waitText: 'Selection (Enter to cancel): ' }, { input: '\n' }] },
  'login-invalid-selection': { login: 'pipe', steps: [
    { waitText: 'Selection (Enter to cancel): ' }, { input: '999\n' },
    { waitText: 'Enter one of the listed numbers.' }, { waitText: 'Selection (Enter to cancel): ' }, { input: '\n' },
  ] },
  'login-api-key': { login: 'tty', steps: [loginChoice, fixtureKey, { waitText: 'Enter your DiscreteStack API key: ' },
    { input: 'synthetic-key-for-setup\r' }, { waitText: 'Authentication saved by the daemon.' },
  ] },
  'login-cancel-api-key': { login: 'tty', steps: [loginChoice, fixtureKey, { waitText: 'Enter your DiscreteStack API key: ' },
    { input: '\u001b' }, { waitText: 'Selection (Enter to cancel): ' }, { input: '\n' },
    { waitText: 'Selection (Enter to cancel): ' }, { input: '\n' }, { waitText: 'Authentication cancelled.' },
  ] },
  'read-tool': simple([
    ask([text('Read fixture.txt')]), update('tool_call'), end(),
  ], [tool('read', { path: 'fixture.txt' }), answer('The bicycle is violet.', { startDelay: 100 })]),
  'permission-allow': simple([ask([text('Write the fixture.')]), permission, permAnswer('allow'), end()], [
    { ...tool('write', { path: 'fixture.txt', content: 'A blue bicycle.\n' }), startDelay: 100 }, answer('Done.', { startDelay: 100 }),
  ]),
  'permission-deny': simple([ask([text('Write the fixture.')]), permission, permAnswer('deny'), end()], [
    tool('write', { path: 'fixture.txt', content: 'A blue bicycle.\n' }), answer('Not written.', { startDelay: 100 }),
  ]),
  'permission-cancel': simple([ask([text('Write the fixture.')]), permission, permAnswer(), end()], [
    tool('write', { path: 'fixture.txt', content: 'A blue bicycle.\n' }), answer('Not written.', { startDelay: 100 }),
  ]),
  'cancel-during-tool': simple([
    ask([text('Write the fixture.')]), permission, notify('session/cancel', { sessionId: session }), end('cancelled'),
  ], [tool('write', { path: 'fixture.txt', content: 'A blue bicycle.\n' })]),
  'cancel-while-form-open': formSession([
    ask([text('Ask which color.')]), elicit, update('tool_call_update', { status: 'in_progress' }),
    notify('session/cancel', { sessionId: session }), end('cancelled'),
  ], [tool('ask_user', { question: 'Which color?' })]),
  'prompt-busy': simple([
    ask([text('Hold the first turn.')]), update('agent_message_chunk'),
    ask([text('A concurrent prompt.')], 4), error(4), notify('session/cancel', { sessionId: session }), end('cancelled'),
  ], [{ parts: [{ text: 'Starting.' }, { text: 'Unreachable.', after: 'never' }] }]),
  'cancel-during-reply': inSession([
    ask([text('Wait for cancellation.')]), update('agent_message_chunk'), notify('session/cancel', { sessionId: session }), end('cancelled'), ...close(),
  ], [{ parts: [{ text: 'Starting.' }, { text: 'Unreachable.', after: 'never' }] }]),
};
