import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { createServer } from 'node:net';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = new URL('./', import.meta.url);
const felan = new URL('../../original/apps/felan/dist/client/', here);
const daemon = new URL('../../original/apps/daemon/dist/daemon/target.js', here).href;
const cases = new URL('../../migration/session-cases/', here);
const output = new URL('recordings/', here);
const protocolPath = new URL('../../original/packages/session-protocol/dist/index.js', here);
if (process.versions.node.split('.')[0] !== '22' || !existsSync(new URL('client.js', felan)) || !existsSync(protocolPath)) {
  console.error('Skipping client recording. Node 22 and built Felan TypeScript packages are required.');
  process.exit(77);
}
const protocol = await import(protocolPath);
const { createSessionState, reduceSession } = await import(new URL('reducer.js', felan));
function rows(path, side = 'server') {
  return readFileSync(new URL(`${path}/${side}-frames.jsonl`, cases), 'utf8').trim().split('\n').map(line => JSON.parse(line));
}

const scenarios = [
  'reference/s01', 'reference/s02', 'reference/s04', 'reference/s05', 'reference/s06',
  'reference/compact-branch', 'reference/input-queue', 'reference/process-control', 'reference/session-actions',
  'reference-k4/context-report', 'reference-k4/execution-steer', 'reference-k4/skill-command-delivery',
  'reference-k4-title/rename-generated-title', 'reference-k7/anthropic-messages', 'reference-k7/openai-responses',
  'reference-k8/insights-open', 'reference-k8/memory-projection', 'reference-k8/rtk-streaming', 'reference-k9/remote-prompt',
];
const snapshotAction = (snapshot, bufferGeneration) => ({ type: 'snapshot', snapshot, bufferGeneration });
const updateAction = update => ({ type: 'update', update });
const signature = s => createHash('sha256').update(JSON.stringify([
  s.session, s.snapshotBytes, s.status, s.buffered, s.bufferedBytes, s.bufferGeneration, s.discardedRevision,
  s.recoveryAttempts, s.recoveredStreams, s.snapshot ?? null, s.recoveryCause ?? null,
])).digest('hex');
function expand(action) {
  const { fill, ...input } = action;
  if (!fill) return input;
  const snapshot = structuredClone(input.snapshot);
  for (const { field, char, count, suffix = '' } of fill) {
    if (field === 'title') snapshot.title = char.repeat(count) + suffix;
    else snapshot.activeStreams[field].text = char.repeat(count) + suffix;
  }
  return { ...input, snapshot };
}
function runCase(name, session, actions) {
  let state = createSessionState(session);
  return { name, session, actions, hashes: actions.map(action => {
    try { state = reduceSession(state, expand(action)); return signature(state); }
    catch (error) { return `error: ${error.message}`; }
  }) };
}

function realCases(path) {
  const live = new Map();
  for (const { connection, frame } of rows(path)) {
    if (frame.result?.snapshot) {
      const snapshot = protocol.parseOperationResult('attach', frame.result).snapshot;
      const key = `${connection}:${snapshot.session}`;
      if (!live.has(key)) live.set(key, { session: snapshot.session, actions: [] });
      live.get(key).actions.push(snapshotAction(snapshot));
    } else if (frame.rev || frame.stream) {
      const current = live.get(`${connection}:${frame.session}`);
      if (current) current.actions.push(updateAction(protocol.parseServerEnvelope(frame)));
    }
  }
  return [...live.entries()].filter(([, { actions }]) => actions.length > 1).map(([key, { session, actions }]) => runCase(`${path}/${key}`, session, actions));
}

function unitCases() {
  const session = 'session';
  const base = {
    session, root: session, revision: 0, cwd: '/fixture', title: '', state: 'open', residency: 'warm', branch: 'main',
    history: { revision: 0, branch: 'main', entries: [] }, thinking: 'off', run: { state: 'idle' }, queue: [],
    policy: { effective: 'host-default', generation: 0 }, catalog: { tools: [], commands: [] }, tools: [], processes: [], children: [],
    interactions: [], presentation: [], activeStreams: [], completionOnlyStreams: [],
  };
  const cut = (rev = 0, options = {}, generation) => snapshotAction({ ...base, revision: rev, history: { ...base.history, revision: rev }, ...options }, generation);
  const event = (rev, change = { type: 'future.optional' }) => updateAction(protocol.parseSessionEvent({ v: 1, session, rev, change }));
  const stream = (text, offset = 0, kind = 'assistant', message = 'message') => updateAction({ v: 1, session, stream: { id: kind, message, kind, offset }, text });
  const prefix = (text, offset) => [{ id: 'assistant', message: 'message', kind: 'assistant', text, offset }];
  const status = n => ({ id: 'status', kind: 'status', key: 'count', value: { kind: 'tokens', value: n }, fallback: 'Tokens' });
  const doc = revision => ({ id: 'doc', kind: 'document', revision, title: 'Document', markdown: 'Content', fallback: 'Document', actions: [] });
  const presentation = (rev, value) => event(rev, { type: 'presentation.updated', presentation: value });
  const tool = (id, state = 'running', output = 'a') => ({ id, name: 'read', message: 'message', state, output, truncated: false });
  const toolEvent = (rev, value) => event(rev, { type: 'tool.updated', tool: value });
  const sequences = {
    'presentation-regression': [cut(), presentation(1, doc(5)), presentation(2, doc(4)), cut(2, { presentation: [doc(6)] }), presentation(3, status(1)), presentation(4, status(2))],
    'duplicate-and-unknown-events': [cut(), event(1), event(1), toolEvent(2, tool('t')), toolEvent(2, tool('t')), toolEvent(3, tool('t', 'completed', 'abc'))],
    'buffer-and-cutover': [cut(), event(3, { type: 'model.updated', model: { provider: 'fixture', id: 'new' }, thinking: 'high' }), event(2), cut(2)],
    'unicode-race': [stream('😀', 1), stream('思', 0, 'thinking'), cut(0, { activeStreams: prefix('A', 1) }), stream('😀', 1), stream('考', 1, 'thinking')],
    'stream-gap-to-completion': [cut(), stream('missing', 4), cut(), stream('ignore'), event(1, { type: 'message.completed', message: { id: 'message', entryId: 'entry', role: 'assistant', timestamp: 1, content: [{ type: 'text', text: 'authoritative' }] } }), stream('late')],
    'recovered-prefix-and-limit': [cut(), stream('✓', 2), cut(0, { activeStreams: prefix('A😀', 2) }), event(1, { type: 'stream.completion_only', stream: { id: 'assistant', message: 'message', kind: 'assistant', reason: 'limit' } }), stream('ignore', 3)],
    'different-stream-message': [cut(), stream('open'), stream('wrong', 0, 'thinking', 'other')],
    'recovery-budget': [cut(), event(10), ...Array.from({ length: 4 }, () => ({ type: 'recovery_started' }))],
    'overflow-invalidation': [cut(), ...Array.from({ length: 1028 }, (_, i) => event(i + 2)), cut(1029, {}, 0), cut(1029, {}, 1)],
    'stale-cross-session-disconnect': [cut(), cut(2), cut(1), cut(2, { session: 'other' }), cut(2, { run: { state: 'running', id: 'run' } }), { type: 'disconnected' }],
    'trim-finished-tools': [cut(0, { tools: Array.from({ length: 256 }, (_, i) => tool(`tool-${i}`, i === 0 ? 'running' : 'completed')) }), toolEvent(1, tool('last'))],
    'trim-running-tools': [cut(0, { tools: Array.from({ length: 256 }, (_, i) => tool(`tool-${i}`)) }), toolEvent(1, tool('last'))],
  };
  const process = (id, state = 'exited') => ({ id, session, root: session, kind: 'foreground', state, command: id, startedAt: 1, controllable: false, outputOffset: 0 });
  const child = (index, state = 'idle') => ({ session: `child-${index}`, parent: session, root: session, title: '', run: { state }, state: 'open' });
  const waiting = { id: 'question', scope: { kind: 'session', session, root: session }, request: { kind: 'confirm', title: 'Continue?', message: 'Confirm' }, createdAt: 1, state: 'waiting' };
  const run = (rev, id) => event(rev, { type: 'run.updated', run: id ? { state: 'running', id } : { state: 'idle' } });
  const near = spare => ({ ...cut(), fill: [{ field: 'title', char: 'x', count: protocol.LIMITS.pageBytes - Buffer.byteLength(JSON.stringify(base)) - spare }] });
  Object.assign(sequences, {
    'processes-move-last': [cut(0, { processes: Array.from({ length: 256 }, (_, i) => process(`process-${i}`, i === 0 ? 'running' : 'exited')) }),
      event(1, { type: 'process.updated', process: process('new', 'running') }), event(2, { type: 'process.updated', process: process('process-5') }), event(3, { type: 'process.updated', process: process('new') })],
    'keep-active-children': [cut(0, { children: Array.from({ length: 258 }, (_, i) => child(i, i === 0 ? 'running' : 'idle')) }), run(1)],
    'remove-resolved-interaction': [cut(), event(1, { type: 'interaction.requested', interaction: waiting }), event(2, { type: 'interaction.resolved', interaction: { ...waiting, state: 'cancelled', resolvedAt: 2, result: { cancelled: true, reason: 'user' } } })],
    'recompute-overestimate': [near(16), run(1), cut(2)],
    'reject-greater-revision-at-page-limit': [near(4), run(1, 'run')],
    'escaped-stream-growth': [near(256), stream('😀\n'.repeat(16)), run(1, 'x'.repeat(128))],
    'reject-page-limit': [near(4), stream('😀\n'), near(-1)],
  });
  for (const char of ['x', '思', '😀']) {
    const width = Buffer.byteLength(char);
    const capacity = protocol.LIMITS.activeStreamBytes - 1;
    const count = Math.floor(capacity / width);
    const suffix = 'x'.repeat(capacity % width);
    const offset = count + suffix.length;
    sequences[`stream-limit-${width}`] = [{ ...cut(0, { activeStreams: prefix('', offset) }), fill: [{ field: 0, char, count, suffix }] }, stream('x', offset), stream('x', offset + 1)];
  }
  return Object.entries(sequences).map(([name, actions]) => runCase(`unit/${name}`, session, actions));
}

async function recordFrames(root) {
  const directory = join(root, 'r');
  const home = join(root, 'h');
  const agentDir = join(directory, 'agent');
  const runtime = join(directory, 'runtime');
  const endpoint = join(runtime, 'ipc.sock');
  for (const path of [directory, runtime, home, agentDir]) mkdirSync(path, { mode: 0o700 });
  process.env.HOME = home;
  process.env.FELAN_AGENT_DIR = agentDir;
  process.env.TMPDIR = root;
  const target = { kind: 'isolated', directory, namespaceId: 'c1-fixture', storeRoots: [directory] };
  registerHooks({ load(url, context, next) {
    const result = next(url, context);
    if (url !== daemon) return result;
    let source = Buffer.from(result.source).toString();
    const replace = (old, value) => {
      assert.equal(source.split(old).length, 2, 'The daemon target build changed. Refusing to start.');
      source = source.replace(old, value);
    };
    replace('const home = canonicalRealpath(account.homedir);', `const home = canonicalRealpath(${JSON.stringify(home)});`);
    replace('join(temp, `felan-${account.uid}-daemon-v1`)', JSON.stringify(join(root, 'coordinator')));
    replace('export function resolveDaemonTarget(target) {', `export function resolveDaemonTarget(target) {
      if (target?.kind !== 'isolated' || target.directory !== ${JSON.stringify(directory)}) throw Error('Refusing non-fixture target');`);
    return { ...result, source };
  } });
  const { SessionClient } = await import(new URL('client.js', felan));
  const path = 'reference/s01';
  const recorded = rows(path, 'client').filter(row => row.connection === 'a').slice(0, 6).map(row => row.frame);
  const recordedFrames = rows(path).filter(row => row.connection === 'a').map(row => row.frame);
  const response = request => structuredClone(recordedFrames.find(frame => frame.re === request.id));
  const session = response(recorded[2]).result.sessionId;
  const identity = { ...response(recorded[0]).result.identity, namespaceId: target.namespaceId, agentDir, rootSet: [directory] };
  const replies = recorded.map(request => [response(request)]);
  replies[0][0].result.identity = identity;
  replies[1][0].result.identity = identity;
  const prompt = recordedFrames.findIndex(frame => frame.re === recorded[4].id);
  const attach = recordedFrames.findIndex(frame => frame.re === recorded[3].id);
  replies[4].unshift(...recordedFrames.slice(attach + 1, prompt));
  replies[5].unshift(...recordedFrames.slice(prompt + 1, recordedFrames.findIndex(frame => frame.re === recorded[5].id)));
  const operations = recorded.map(({ op, params }, i) => ({ op, params, ...(i >= 3 ? { session } : {}), ...(op === 'prompt' ? { id: recorded[i].id } : {}) }));
  const expected = [];
  const sockets = new Set();
  let serverError;
  const server = createServer(socket => {
    sockets.add(socket);
    socket.on('close', () => sockets.delete(socket));
    socket.on('error', error => serverError ??= error);
    const decoder = new protocol.JsonLineDecoder();
    socket.on('data', chunk => {
      try {
        for (const frame of decoder.push(chunk)) {
          const i = expected.length;
          assert.equal(frame.op, operations[i]?.op);
          expected.push(operations[i].id ? frame : { ...frame, id: '<generated>' });
          for (const reply of replies[i]) socket.write(protocol.encodeFrame(reply.re ? { ...reply, re: frame.id } : reply));
        }
      } catch (error) { serverError = error; socket.destroy(); }
    });
  });
  await new Promise((ok, fail) => server.listen(endpoint, ok).once('error', fail));
  chmodSync(endpoint, 0o600);
  const client = new SessionClient({ target, clientVersion: 'c1-recording', kind: 'headless', reconnectAttempts: 0, requestTimeoutMs: 2000, retries: 0 });
  const guard = setTimeout(() => client.close(), 5_000);
  try {
    await client.connect();
    for (const operation of operations.slice(1)) {
      const { op, params, id, session } = operation;
      const response = op === 'attach' ? await client.attach(session) : op === 'detach' ? await client.detach(session) : await client.request(op, params, { session, id });
      assert.equal(response.outcome, 'accepted', JSON.stringify(response));
      if (id) {
        assert.deepEqual(await client.request(op, params, { session, id: id.toUpperCase() }), response);
        assert.equal((await client.request(op, { ...params, text: 'different' }, { session, id })).error.code, 'request_conflict');
      }
    }
    if (serverError) throw serverError;
    assert.equal(expected.length, operations.length);
    return { directory, identity, operations, replies, expected };
  } finally {
    clearTimeout(guard);
    client.close();
    for (const socket of sockets) socket.destroy();
    await new Promise(resolve => server.close(resolve));
    rmSync(runtime, { recursive: true, force: true });
  }
}

async function recordHelpers() {
  const ui = await import(new URL('ui.js', felan));
  const display = await import(new URL('message-display.js', felan));
  const diagnostics = await import(new URL('diagnostics.js', felan));
  const blocked = await import(new URL('daemon-blocked.js', felan));
  const mismatch = await import(new URL('build-mismatch.js', felan));
  const input = { fields: [{ id: 'answer', kind: 'string', label: 'Answer', required: true, maxLength: 30 }], defaults: { answer: 'Draft' } };
  const form = { title: 'Question', markdown: 'Full **context**', fallback: 'Answer or cancel', input, actions: [
    { id: 'send', label: 'Send', target: 'element', outcome: 'submit' }, { id: 'cancel', label: 'Cancel', target: 'element', outcome: 'cancel' },
  ] };
  const actionOnly = { title: 'Pick', fallback: 'Pick', input: { fields: [] }, actions: form.actions };
  const lines = count => Array.from({ length: count }, (_, i) => `Line ${i + 1}`).join('\n');
  const view = { id: 'view', kind: 'view', revision: 7, title: 'Tasks', fallback: 'Task list',
    fields: [{ id: 'name', label: 'Name', valueKind: 'text' }], items: [{ id: 'one', values: { name: 'First' }, fallback: 'First' }],
    query: { actionId: 'query', values: { answer: 'Current query' } }, paging: { nextActionId: 'next' },
    actions: [{ id: 'query', label: 'Search', target: 'element', outcome: 'submit', input },
      { id: 'open', label: 'Open', target: 'item', outcome: 'submit' }, { id: 'next', label: 'Next page', target: 'element', outcome: 'submit' }] };
  const document = { id: 'document', kind: 'document', revision: 1, title: 'Report', markdown: 'Full report', fallback: 'Report',
    actions: [{ id: 'close', label: 'Close', target: 'element', outcome: 'cancel' }] };
  const status = (key, value) => ({ id: 'status', kind: 'status', key, value, fallback: 'Status' });
  const helpers = [];
  function record(name, value, fn, args = null) {
    try { helpers.push({ name, value, args, expected: fn(value) ?? null }); }
    catch (error) { helpers.push({ name, value, args, error: error.message }); }
  }
  record('uiText', 'a\x1b[31mred\x1b[0m\n\t\r\x7f\u009f', ui.uiText);
  for (const plainText of [false, true]) record('decodeUiMarkdown', 'a\\* &amp; &QUOT; &#x1F600; &#99999999999; &#xD800;', value => ui.decodeUiMarkdown(value, { plainText }), plainText);
  for (const value of [status('memory', { kind: 'text', text: 'Ready' }), status('context', { kind: 'percent', value: 25 }), status('cost', { kind: 'money', value: 1.25, currency: 'USD' }),
    { id: 'progress', kind: 'progress', revision: 1, label: 'Import', state: 'running', fraction: 0.505, fallback: 'Importing', actions: [] }, view, document, { ...document, markdown: '<script>bad</script>' }]) {
    record('presentationText', value, ui.presentationText);
  }
  for (const [name, value, selection, fields, interactive, aborted, example, decide] of [
    ['form', form, 'send', { answer: 'Exact answer' }, true], ['form', form, 'cancel', null, true],
    ['form', form, 'send', {}, true], ['form', form, 'nonexistent', null, true], ['form', form, 'send', {}, true, true],
    ['element', view, '0', { answer: 'Exact answer' }, true], ['element', view, '1', {}, true], ['element', view, '2', {}, true],
    ['element', document, null, null, false],
    ...[
      ['description', { description: 'Review *plain* text & choose.' }, true, 'send', {}],
      ['fallback-only', { fallback: 'Read this before choosing.' }, true, 'send', {}],
      ['description-equals-title', { description: 'Pick', fallback: 'Only the fallback remains.' }],
      ['description-equals-fallback', { description: ' Details ', fallback: 'Details' }],
      ['ordered-parts', { description: 'Details first.', fallback: 'Fallback second.' }],
      ['whitespace-in-title', { title: ' \ufeff\x1b[34mPick\x1b[0m\u00a0\n', description: '\t Details \ufeff' }],
      ['empty-message', {}],
      ['markdown', { markdown: 'Full **context**' }],
      ['fields', { input }, true, 'send', { answer: 'Exact answer' }],
      ['1,000-units', { description: '🧪'.repeat(497) }],
      ['1,001-units', { description: '🧪'.repeat(497) + 'x' }],
      ['16-lines', { description: lines(14) }],
      ['17-lines', { description: lines(15) }],
      ['empty-message-counts-as-line', { title: lines(15), fallback: lines(15) }],
      ['driver-without-decide', { description: 'Review *plain* text & choose.' }, false],
      ['dismissed-decision', { description: 'Choose or dismiss.' }, true, null],
    ].map(([example, overrides, decide = true, selection = 'cancel', fields = null]) =>
      ['form', { ...actionOnly, ...overrides }, selection, fields, true, undefined, example, decide]),
  ]) {
    const calls = [];
    const driver = { async choose(message, choices) { calls.push(['choose', message, choices]); return selection ?? undefined; },
      async fields(message, input) { calls.push(['fields', message, input]); return fields ?? undefined; },
      async display(message) { calls.push(['display', message]); } };
    if (decide) driver.decide = async (title, message, choices) => {
      calls.push(['decide', title, message, choices]); return selection ?? undefined;
    };
    const signal = new AbortController();
    if (aborted) signal.abort();
    const test = { name, example, value, args: { selection, fields, interactive, aborted, decide }, calls };
    try { test.expected = (await (name === 'form' ? ui.presentUiForm(value, driver, signal.signal) : ui.presentUiElement(value, driver, signal.signal, interactive))) ?? null; }
    catch (error) { test.error = error.message; }
    helpers.push(test);
  }
  const examples = rows('reference-k7/openai-responses').filter(row => row.frame.change?.type === 'message.completed');
  for (const { frame } of examples) record('nativeMessage', frame.change.message, display.projectedNativeMessage);
  for (const customType of ['felan-execution-completion', 'felan-background-bash-completion', 'bashExecution']) {
    const details = customType === 'bashExecution' ? { command: 'echo fixture', exitCode: null, cancelled: false, truncated: false, excludeFromContext: true } : { sample: true };
    record('nativeMessage', { role: 'custom', customType, details, timestamp: 1, content: [{ type: 'text', text: 'fixture' }] }, display.projectedNativeMessage);
  }
  const activeStreams = [{ message: 'message', id: 'message:10', kind: 'assistant', text: 'reply', offset: 5 },
    { message: 'message', id: 'message:2', kind: 'thinking', text: 'thought', offset: 7 },
    { message: 'completed', id: 'completed:0', kind: 'assistant', text: 'old', offset: 3 }];
  record('streamingContent', { activeStreams, history: { entries: [{ id: 'completed' }] } }, display.projectedStreamingContent);
  record('diagnosticText', 'line\n\x1b[34m blue', diagnostics.diagnosticText);
  record('describeBlocked', { kind: 'recovery_limit', cause: 'stream_gap' }, diagnostics.describeBlocked);
  record('describeBlocked', { kind: 'attach_failed', outcome: 'indeterminate', code: 'unavailable', message: 'No reply' }, diagnostics.describeBlocked);
  record('formatHostBlocked', { recoverable: true, since: 1, message: 'Still settling', session: '1234567890' }, value => blocked.formatHostBlocked(value, { client: 'cli', daemonRuntime: "/tmp/a b's" }));
  record('formatBuildMismatch', { daemonVersion: '1.0.0', expectedDaemonVersion: '2.0.0' }, value => mismatch.formatDaemonBuildMismatch(value, 'Restart when idle.'));
  return helpers;
}

const supplied = process.argv[2];
if (supplied === '--helpers') {
  const helpers = await recordHelpers();
  writeFileSync(new URL('helpers.json', output), `${JSON.stringify(helpers, null, 2)}\n`);
  console.log(`Recorded ${helpers.length} helper cases.`);
} else if (supplied) {
  const root = realpathSync(supplied);
  assert(root.startsWith(`${realpathSync('/tmp')}/c1-test-`) && dirname(root) === realpathSync('/tmp') && root === supplied);
  console.log(JSON.stringify(await recordFrames(root)));
} else {
  const reducer = [...scenarios.flatMap(realCases), ...unitCases()];
  const helpers = await recordHelpers();
  writeFileSync(new URL('helpers.json', output), `${JSON.stringify(helpers, null, 2)}\n`);
  writeFileSync(new URL('reducer.jsonl', output), `${reducer.map(record => JSON.stringify(record)).join('\n')}\n`);
  const root = mkdtempSync(join(realpathSync('/tmp'), 'c1-record-'));
  try {
    const frames = await recordFrames(root);
    writeFileSync(new URL('frames.json', output), `${JSON.stringify(frames, null, 2)}\n`);
    console.log(`Recorded ${reducer.length} reducer cases, ${helpers.length} helper cases and ${frames.expected.length} request frames.`);
  } finally { rmSync(root, { force: true, recursive: true }); }
}
