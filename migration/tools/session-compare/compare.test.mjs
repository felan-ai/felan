import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { constants, zstdCompressSync, zstdDecompressSync } from 'node:zlib';
const built = ['../../../original/packages/session-protocol/dist/requests.js', '../../../original/apps/daemon/dist/daemon/ipc.js'].every(
  (path) => existsSync(new URL(path, import.meta.url)),
);
const { differences, applyDeclared, normalized, portablePiMessagesStacks } = built ? await import('./normalize.mjs') : {};
const options = { skip: built ? false : 'The TypeScript dist is missing' };

const refs = new URL('../../session-cases/reference/', import.meta.url);
function read(id, from = refs) {
  const root = new URL(id + '/', from);
  return Object.fromEntries(
    readdirSync(root, { recursive: true }).filter((p) => /\.jsonl?$/.test(p)).map(
      (p) => [p, readFileSync(new URL(p, root), 'utf8')],
    ),
  );
}
test('provider byte changes still count and the M1 tools are the only tools offered', options, () => {
  const tools = new Set([
    'read',
    'bash',
    'edit',
    'write',
    'grep',
    'find',
    'ls',
    'ask_user',
    'TaskCreate',
    'TaskUpdate',
    'TaskList',
    'TaskGet',
    'list_background_bash',
    'read_background_bash',
    'wait_background_bash',
    'stop_background_bash',
    'write_background_bash',
  ]);
  for (const id of readdirSync(refs)) {
    const ref = read(id), key = 'provider-requests.jsonl';
    const lines = ref[key].split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const path = ['scenarios', 'scenarios-native-compaction'].map(dir => new URL(`../${dir}/${id}.json`, refs)).find(existsSync);
    const scenario = JSON.parse(readFileSync(path, 'utf8'));
    assert.equal(lines.length, scenario.provider.length, id);
    for (const req of lines) {
      assert.equal(req.method, 'POST');
      assert.equal(req.path, '/v1/chat/completions');
      const body = JSON.parse(req.body);
      if (body.messages[0].content.startsWith('You are a context summarization assistant.')) {
        assert(!Object.hasOwn(body, 'tools'));
        continue;
      }
      const names = body.tools.map((t) => t.function.name);
      assert.equal(names.length, tools.size);
      assert.deepEqual(new Set(names), tools);
    }
    if (!lines.length) continue;
    lines[0].body += ' ';
    const candidate = { ...ref, [key]: lines.map((r) => JSON.stringify(r) + '\n').join('') };
    assert(differences(ref, candidate).some((s) => s.startsWith(key + ':')));
  }
});
const macFixture = '/private/tmp/felan-session-compare-m1', linuxFixture = '/tmp/felan-session-compare-m1';
const digest = value => createHash('sha256').update(value).digest('hex');
const namespace = root => `cli-${digest(`${root}/rt`).slice(0, 32)}`;
const jsonLine = row => JSON.stringify(row) + '\n';

test('durationMs normalizes nonnegative integers and fractions to the same token', options, () => {
  const artifact = (durationMs, sampleMs = 42) => ({
    'transcripts/1.jsonl': jsonLine({ details: { calls: [{ durationMs, sampleMs }] } }),
  });
  assert.deepEqual(differences(artifact(7), artifact(0.125)), []);
  assert.match(normalized(artifact(0.125))['transcripts/1.jsonl'], /"durationMs":"<elapsed-ms>"/);
  assert.equal(differences(artifact(-0.125), artifact(-1)).length, 1);
  assert.equal(differences(artifact('0.125'), artifact(0.125)).length, 1);
  assert.equal(differences(artifact(7, 42), artifact(7, 42.125)).length, 1);
});

test('only codemode result text gets a wall time token across artifacts', options, () => {
  const artifact = (seconds, name = 'codemode', payload = 'Keep this text.') => {
    const text = `Script completed\nWall time ${seconds} seconds\nOutput:\n${payload}`;
    return {
      'transcripts/1.jsonl': jsonLine({ type: 'session', id: 's' }) +
        jsonLine({ message: { role: 'toolResult', toolName: name, toolCallId: 'call', content: [{ type: 'text', text }] } }),
      'server-frames.jsonl': jsonLine({ frame: { session: 's', change: { type: 'message.completed', message: { content: [{ type: 'tool_result', id: 'call', text }] } } } }) +
        jsonLine({ frame: { session: 's', change: { type: 'tool.updated', tool: { name, id: 'call', output: text } } } }),
      'provider-requests.jsonl': jsonLine({ body: JSON.stringify({ messages: [
        { role: 'assistant', tool_calls: [{ id: 'call', function: { name } }] },
        { role: 'tool', tool_call_id: 'call', content: text },
      ] }) }),
    };
  };
  assert.deepEqual(differences(artifact(0.1), artifact(12)), []);
  const results = normalized(artifact(0.1));
  for (const result of Object.values(results)) assert.match(result, /Wall time <seconds> seconds/);
  assert.equal(differences(artifact(0.1, 'bash'), artifact(12, 'bash')).length, 3);
  assert.equal(differences(artifact(0.1), artifact(0.1, 'codemode', 'Keep another text.')).length, 3);
  const user = seconds => ({ 'transcripts/1.jsonl': jsonLine({ message: { role: 'user', content: [{ type: 'text', text: `Wall time ${seconds} seconds` }] } }) });
  assert.equal(differences(user(0.1), user(12)).length, 1);
});

function portableArtifacts(root, uid, change = {}) {
  const cwd = `${root}/work`, key = digest(cwd), ns = namespace(root);
  const slug = `--${cwd.slice(1).replaceAll('/', '-')}--`;
  const toolResult = `Wrote ${root}/work/report.md\nKeep this file.`;
  const body = JSON.stringify({ messages: [{ role: 'tool', content: change.provider ?? toolResult }] });
  return {
    'fixture.json': jsonLine({ root, uid }),
    'client-frames.jsonl': jsonLine({ frame: { op: 'sessions.create', params: { cwd: change.cwd ?? cwd } } }),
    'server-frames.jsonl': jsonLine({ frame: { result: {
      principal: change.principal ?? `local:${uid}:${ns}`, identity: { namespaceId: change.namespace ?? ns }, exitCode: change.exitCode ?? 501,
    } } }),
    'provider-requests.jsonl': jsonLine({ headers: { 'content-encoding': 'zstd' }, body,
      bodyBase64: change.compressed ?? zstdCompressSync(Buffer.from(body)).toString('base64') }),
    'transcripts/1.jsonl': jsonLine({ message: { content: change.transcript ?? toolResult } }),
    'transcripts/paths.json': jsonLine([`sessions/${change.slug ?? slug}/fixture.jsonl`]),
    'control-store.json': JSON.stringify({ meta: [{ key: 'namespace', value: change.storeNamespace ?? ns }], sessions: [{ id: 's',
      data: JSON.stringify({ cwd, piPath: `${root}/rt/agent/sessions/${slug}/fixture.jsonl` }) }] }, null, 2) + '\n',
    'platform-http.jsonl': jsonLine({ body: { p_events: [{ text: change.platform ?? toolResult }] } }),
    'memory/run/manifest.json': JSON.stringify({ projectKey: change.key ?? key, projectRoot: cwd,
      path: `${root}/rt/agent/memory/v1/projects/${change.projectPath ?? key}/current` }, null, 2) + '\n',
  };
}
test('fixture paths, cwd directory and project key compare across machines without masking other values', options, () => {
  const mac = portableArtifacts(macFixture, 501), linux = portableArtifacts(linuxFixture, 1000);
  const recording = { ...mac };
  delete recording['fixture.json'];
  assert.deepEqual(differences(recording, linux), []);
  assert.deepEqual(differences(linux, mac), []);
  for (const [file, change] of [
    ['client-frames.jsonl', { cwd: `${linuxFixture}-other/work` }],
    ['client-frames.jsonl', { cwd: `/elsewhere${linuxFixture}/work` }],
    ['client-frames.jsonl', { cwd: `${macFixture}/work` }],
    ['transcripts/paths.json', { slug: '--other-work--' }],
    ['transcripts/1.jsonl', { transcript: `Wrote ${linuxFixture}/work/other.md\nKeep this file.` }],
    ['platform-http.jsonl', { platform: `Wrote ${linuxFixture}/work/other.md\nKeep this file.` }],
    ['memory/run/manifest.json', { key: digest(`${macFixture}/work`) }],
    ['memory/run/manifest.json', { projectPath: digest(`${macFixture}/work`) }],
  ]) assert(differences(mac, portableArtifacts(linuxFixture, 1000, change)).some(d => d.startsWith(`${file}:`)));
});

test('comparison slot roots normalize only their own fixture values', options, () => {
  const baseline = portableArtifacts(macFixture, 501);
  for (const slot of [1, 2, 3]) {
    const root = `/private/tmp/felan-session-compare-s${slot}`;
    assert.equal(root.length, macFixture.length);
    assert.deepEqual(differences(baseline, portableArtifacts(root, 501)), []);
    assert(differences(baseline, portableArtifacts(root, 501, { cwd: `${macFixture}/work` }))
      .some(difference => difference.startsWith('client-frames.jsonl:')));
  }
  for (const suffix of ['s0', 's10', 's1-other', 'm2']) {
    assert.throws(() => differences(baseline, portableArtifacts(`/private/tmp/felan-session-compare-${suffix}`, 501)),
      /Invalid session comparison fixture metadata/);
  }
});

test('Chrome ownership warnings only compare equal for the capture platform and warning field', options, () => {
  const macText = 'This host cannot verify ownership of local Chrome.';
  const linuxText = 'Existing-Chrome ownership verification is currently available only on macOS.';
  const warning = (root, uid, platform, text, fields = {}) => ({
    'fixture.json': jsonLine({ root, uid, platform }),
    'server-frames.jsonl': jsonLine({ frame: { change: { type: 'presentation.updated', presentation: {
      id: 'notification:warning', kind: 'notification', level: 'warning', text, ...fields,
    } } } }),
  });
  const mac = warning(macFixture, 501, undefined, macText);
  const linux = warning(linuxFixture, 1000, 'linux', linuxText);
  assert.deepEqual(differences(mac, linux), []);
  for (const candidate of [
    warning(linuxFixture, 1000, 'linux', macText),
    warning(linuxFixture, 1000, 'linux', `${linuxText} Retry later.`),
    warning(linuxFixture, 1000, 'linux', linuxText, { level: 'info' }),
    warning(linuxFixture, 1000, 'linux', linuxText, { id: 'other' }),
  ]) assert.equal(differences(linux, candidate).length, 1);
});

test('Chrome authorization results compare across platforms only in the matching tool fields', options, () => {
  const macReason = 'This host cannot verify ownership of local Chrome.';
  const linuxReason = 'Existing-Chrome ownership verification is currently available only on macOS.';
  const caseFiles = (root, uid, platform, message, override = {}) => {
    const result = JSON.stringify({ operation: 'authorize', state: 'unavailable', message });
    const name = override.name ?? 'browser_authorize';
    const projection = {
      role: 'tool', content: [{ type: 'tool_result', id: 'auth', text: result }],
      details: { felanMessage: { kind: 'tool', name } },
    };
    const body = JSON.stringify({ messages: [
      { role: 'assistant', tool_calls: [{ id: 'auth', function: { name } }] },
      { role: 'tool', tool_call_id: override.callId ?? 'auth', content: result },
    ] });
    const compressed = zstdCompressSync(Buffer.from(body)).toString('base64');
    return {
      'fixture.json': jsonLine({ root, uid, platform }),
      'server-frames.jsonl': [
        { type: 'message.completed', message: projection },
        { type: 'tool.updated', tool: { name, state: 'completed', output: result } },
        { type: 'branch.updated', history: { entries: [projection] } },
      ].map(change => jsonLine({ frame: { change } })).join(''),
      'transcripts/1.jsonl': jsonLine({ message: {
        role: 'toolResult', toolName: name, content: [{ type: 'text', text: result }],
      } }),
      'provider-requests.jsonl': jsonLine({ path: '/v1/chat/completions',
        headers: { 'content-encoding': 'zstd' }, body, bodyBase64: override.compressed ?? compressed,
      }),
    };
  };
  const mac = caseFiles(macFixture, 501, undefined, macReason);
  const linux = caseFiles(linuxFixture, 1000, 'linux', linuxReason);
  assert.notEqual(Buffer.byteLength(JSON.parse(mac['provider-requests.jsonl']).body),
    Buffer.byteLength(JSON.parse(linux['provider-requests.jsonl']).body));
  assert.deepEqual(differences(mac, linux), []);
  for (const invalid of [macReason, `${linuxReason} Retry later.`]) {
    assert.equal(differences(mac, caseFiles(linuxFixture, 1000, 'linux', invalid)).length, 3);
  }
  assert.equal(differences(caseFiles(macFixture, 501, undefined, macReason, { name: 'browser' }),
    caseFiles(linuxFixture, 1000, 'linux', linuxReason, { name: 'browser' })).length, 3);
  for (const override of [
    { callId: 'other' },
    { compressed: JSON.parse(mac['provider-requests.jsonl']).bodyBase64 },
  ]) {
    const diff = differences(mac, caseFiles(linuxFixture, 1000, 'linux', linuxReason, override));
    assert.equal(diff.length, 1);
    assert.match(diff[0], /^provider-requests[.]jsonl:/);
  }
});

test('only the fixture principal and path-derived namespace get identity tokens', options, () => {
  const mac = portableArtifacts(macFixture, 501);
  assert.deepEqual(differences(mac, portableArtifacts(linuxFixture, 1000)), []);
  for (const [file, change] of [
    ['server-frames.jsonl', { principal: `local:501:${namespace(linuxFixture)}` }],
    ['server-frames.jsonl', { principal: `local:1000:${namespace(macFixture)}` }],
    ['server-frames.jsonl', { namespace: namespace(macFixture) }],
    ['server-frames.jsonl', { exitCode: 1000 }],
    ['control-store.json', { storeNamespace: namespace(macFixture) }],
  ]) assert(differences(mac, portableArtifacts(linuxFixture, 1000, change)).some(d => d.startsWith(`${file}:`)));
});

test('portable provider paths preserve the suffix, spelling of other bytes and compressed payload verification', options, () => {
  const mac = portableArtifacts(macFixture, 501), linux = portableArtifacts(linuxFixture, 1000);
  const provider = 'provider-requests.jsonl';
  assert.deepEqual(differences(mac, linux), []);
  for (const change of [{ provider: `Wrote ${linuxFixture}/work/other.md\nKeep this file.` }, { compressed: 'not-the-request' }]) {
    assert(differences(mac, portableArtifacts(linuxFixture, 1000, change)).some(d => d.startsWith(`${provider}:`)));
  }
  const row = JSON.parse(linux[provider]);
  const checksummed = zstdCompressSync(Buffer.from(row.body), { params: { [constants.ZSTD_c_checksumFlag]: 1 } });
  assert.equal(zstdDecompressSync(checksummed).toString('utf8'), row.body);
  assert(differences(mac, portableArtifacts(linuxFixture, 1000, { compressed: checksummed.toString('base64') }))
    .some(d => d.startsWith(`${provider}:`)));
  row.body += ' ';
  row.bodyBase64 = zstdCompressSync(Buffer.from(row.body)).toString('base64');
  assert(differences(mac, { ...linux, [provider]: jsonLine(row) }).some(d => d.startsWith(`${provider}:`)));
});

function promptAt(session, start) {
  const time = start.toString(16).padStart(12, '0');
  const id = `${time.slice(0, 8)}-${time.slice(8)}-7000-8000-000000000001`;
  return jsonLine({ frame: { id, op: 'prompt', session, params: {} } });
}

test('Pi Messages replaces only a recorded tool-addition time within the capture', options, () => {
  const provider = 'provider-requests.jsonl', transcript = 'transcripts/1.jsonl';
  const session = 'c0de0000-c0de-4c0d-8000-000000000001';
  const now = Date.parse('2026-12-12T12:00:00.000Z');
  function capture(start, { offset = 1, skew = 0, path = '/v1/messages', toolsAdded = [{ name: 'read' }], other = 0,
    sessionId = session } = {}) {
    const entry = { role: 'system', content: '', timestamp: start + offset, toolsAdded };
    const messages = [{ ...entry, timestamp: entry.timestamp + skew }, { role: 'user', content: 'Keep this clock.', timestamp: now + other }];
    return {
      'client-frames.jsonl': promptAt(session, start),
      [transcript]: jsonLine({ type: 'session', id: session }) +
        jsonLine({ type: 'message', timestamp: new Date(start + 2).toISOString(), message: entry }),
      [provider]: jsonLine({ method: 'POST', path, headers: { accept: 'text/event-stream' },
        body: JSON.stringify({ model: 'fixture-radius', context: { messages }, options: { sessionId } }) }),
    };
  }
  const left = capture(now), right = capture(now + 100);
  assert.deepEqual(normalized(left)[provider], normalized(right)[provider]);
  for (const change of [{ skew: 1 }, { offset: -1 }, { offset: 3 }, { path: '/v1/chat/completions' },
    { toolsAdded: [] }, { toolsAdded: [{ name: 'grep' }] }, { other: 1 }]) {
    assert(differences(left, capture(now + 100, change)).some(d => d.startsWith(`${provider}:`)), JSON.stringify(change));
  }
  const unlinked = capture(now, { sessionId: 'other-session' });
  assert.equal(normalized(unlinked)[provider], unlinked[provider]);
  const row = JSON.parse(right[provider]);
  row.body += ' ';
  assert(differences(left, { ...right, [provider]: jsonLine(row) }).some(d => d.startsWith(`${provider}:`)));
});

test('Pi Messages history clocks require exact same-session copies made during the capture', options, () => {
  const provider = 'provider-requests.jsonl', transcript = 'transcripts/1.jsonl';
  const session = 'c0de0000-c0de-4c0d-8000-000000000001', now = Date.parse('2026-12-12T12:00:00.000Z');
  function capture(start, { change, requestOnly, index = 0 } = {}) {
    const messages = [
      { role: 'user', content: 'hello', timestamp: start + 1 },
      { role: 'assistant', api: 'pi-messages', content: [], timestamp: start + 2, durationMs: start === now ? 5 : 6 },
      { role: 'toolResult', content: [], timestamp: start + 9, durationMs: start === now ? 1 : 2 },
    ];
    if (change) Object.assign(messages[index], change);
    const rows = messages.map(message => jsonLine({ type: 'message', timestamp: new Date(start + 10).toISOString(), message }));
    if (requestOnly) Object.assign(messages[index], requestOnly);
    return {
      'client-frames.jsonl': promptAt(session, start),
      [transcript]: jsonLine({ type: 'session', id: session }) + rows.join(''),
      [provider]: jsonLine({ method: 'POST', path: '/v1/messages', headers: { accept: 'text/event-stream' },
        body: JSON.stringify({ model: 'fixture-radius', context: { messages }, options: { sessionId: session } }) }),
    };
  }
  const left = capture(now), later = now + 100;
  assert.deepEqual(differences(left, capture(later)), []);
  for (const change of [{ timestamp: later - 1 }, { timestamp: later + 11 }]) {
    for (const index of [0, 1, 2]) assert(differences(left, capture(later, { index, change })).some(d => d.startsWith(`${provider}:`)));
  }
  for (const [index, change] of [[1, { durationMs: 11 }], [2, { durationMs: -1 }], [0, { content: 'wrong text' }],
    [1, { api: 'anthropic-messages' }]]) {
    assert(differences(left, capture(later, { index, change })).some(d => d.startsWith(`${provider}:`)));
  }
  for (const [index, requestOnly] of [[0, { timestamp: later + 2 }], [1, { durationMs: 5 }], [2, { timestamp: later + 8 }]]) {
    assert(differences(left, capture(later, { index, requestOnly })).some(d => d.startsWith(`${provider}:`)));
  }
});

test('Pi Messages replaces only the fixture port in a stored response failure URL', options, () => {
  const transcript = 'transcripts/1.jsonl';
  function capture(providerPort, { host = '127.0.0.1', port = providerPort, path = '/v1/messages', status = 400,
    type = 'pi_messages_response_failure', recordedPort = providerPort } = {}) {
    const url = `http://${host}:${port}${path}`;
    const details = { version: 1, provider: 'radius', model: 'fixture-radius', url, status };
    const message = { role: 'assistant', api: 'pi-messages', provider: 'radius', model: 'fixture-radius', stopReason: 'error',
      diagnostics: [{ type, details }] };
    return {
      'fixture.json': jsonLine({ root: macFixture, uid: 501, providerPort: recordedPort }),
      [transcript]: jsonLine({ type: 'message', message }),
    };
  }
  const left = capture(31000), right = capture(31001);
  assert.deepEqual(differences(left, right), []);
  for (const change of [{ host: 'localhost' }, { port: 31000 }, { path: '/v1/chat/completions' }, { status: 401 },
    { type: 'other_response_failure' }, { recordedPort: null }, { recordedPort: '31001' }]) {
    assert(differences(left, capture(31001, change)).some(d => d.startsWith(`${transcript}:`)), JSON.stringify(change));
  }
  const exportOf = files => ({ 'fixture.json': files['fixture.json'], 'exports/session.jsonl': files[transcript] });
  assert(differences(exportOf(left), exportOf(right)).some(d => d.startsWith('exports/session.jsonl:')));
});

test('Pi Messages replaces only an in-capture detail clock in a recorded response failure', options, () => {
  const transcript = 'transcripts/1.jsonl', session = 'c0de0000-c0de-4c0d-8000-000000000001';
  const now = Date.parse('2026-12-12T12:00:00.000Z');
  function capture(start, { timestampMs = start + 2, diagnosticTime = start + 4, providerPort = 31000 } = {}) {
    const details = { version: 1, provider: 'radius', model: 'fixture-radius', url: 'http://127.0.0.1:31000/v1/messages', timestampMs };
    const message = { role: 'assistant', api: 'pi-messages', provider: 'radius', model: 'fixture-radius', stopReason: 'error',
      timestamp: start + 3, diagnostics: [{ type: 'pi_messages_response_failure', timestamp: diagnosticTime, details }] };
    return {
      'fixture.json': jsonLine({ root: macFixture, uid: 501, providerPort }),
      'client-frames.jsonl': promptAt(session, start),
      [transcript]: jsonLine({ type: 'session', id: session }) +
        jsonLine({ type: 'message', timestamp: new Date(start + 5).toISOString(), message }),
    };
  }
  const left = capture(now), later = now + 100;
  assert.deepEqual(differences(left, capture(later)), []);
  for (const change of [{ timestampMs: later - 1 }, { timestampMs: later + 4 }, { timestampMs: String(later + 2) },
    { diagnosticTime: later + 2 }, { diagnosticTime: later + 6 }, { providerPort: 31001 }]) {
    assert.match(normalized(capture(later, change))[transcript], /"timestampMs":"?\d/);
    assert(differences(left, capture(later, change)).some(d => d.startsWith(`${transcript}:`)));
  }
});

test('Pi Messages reference stacks replace only the captured checkout URL in frames', options, () => {
  const transcript = 'transcripts/1.jsonl', checkout = '/var/fictional/checkout with spaces';
  const location = 'file:///var/fictional/checkout%20with%20spaces';
  const stack = `Error: ${location}/text\n    at named (${location}/node_modules/pi.js:10:2)\n` +
    `    at ${location}/node_modules/pi.js:12:8\n    at ${location}-other/tool.js:3:9`;
  const error = { message: 'A response failed.', stack };
  const files = {
    'fixture.json': jsonLine({ root: macFixture, uid: 501, checkout }),
    [transcript]: jsonLine({ type: 'message', message: { role: 'assistant', api: 'pi-messages', provider: 'radius', model: 'm',
      stopReason: 'error', diagnostics: [
        { type: 'pi_messages_response_failure', details: { version: 1, provider: 'radius', model: 'm' }, error },
        { type: 'another_failure', error },
      ] } }),
  };
  const portable = portablePiMessagesStacks(files);
  const [pi, other] = JSON.parse(portable[transcript]).message.diagnostics;
  assert.equal(pi.error.stack, stack.replaceAll(`${location}/node_modules/`, 'file:///fixture-checkout/node_modules/'));
  assert.deepEqual(other.error, error);
  assert.equal(portable['fixture.json'], files['fixture.json']);
  assert.deepEqual(differences(files, portable), []);
});

test('fixture-dependent request sizes are checked against the exact canonical request', options, async () => {
  const { canonicalRequestPayload } = await import('../../../original/packages/session-protocol/dist/requests.js');
  const request = root => ({ v: 1, id: '01a23827-7c85-74dd-9890-a9562a76e247', op: 'sessions.create', params: { cwd: `${root}/work` } });
  function artifacts(root, uid, corrupt = false) {
    const frame = request(root), payload = canonicalRequestPayload(frame);
    const data = { id: frame.id, op: frame.op, admittedAt: 1800000000000, retainUntil: 1800000000000,
      identity: { sha256: digest(payload), bytes: Buffer.byteLength(payload) + Number(corrupt) } };
    return {
      'fixture.json': jsonLine({ root, uid }), 'client-frames.jsonl': jsonLine({ frame }),
      'control-store.json': JSON.stringify({ requests: [{ id: frame.id, data: JSON.stringify(data) }] }, null, 2) + '\n',
    };
  }
  const mac = artifacts(macFixture, 501);
  assert.deepEqual(differences(mac, artifacts(linuxFixture, 1000)), []);
  assert.equal(differences(mac, artifacts(linuxFixture, 1000, true)).length, 1);
});

test('composition digests keep the host config after verifying the checkout-dependent values', options, async () => {
  const { fixtureMetadata, legacyFixtureMetadata } = await import('./fixture-metadata.mjs');
  const key = 'server-frames.jsonl';
  const host = name => fileURLToPath(new URL(`../../session-cases/host.${name}.json`, import.meta.url));
  const metadata = await fixtureMetadata({ root: linuxFixture, host: host('m1') });
  const legacy = legacyFixtureMetadata(metadata);
  const wrap = (fixture, composition) => ({ 'fixture.json': jsonLine(fixture),
    [key]: jsonLine({ frame: { result: { composition: { managerPackage: '@felan-ai/felan', ...composition } } } }) });
  const mac = wrap(legacy, legacy.composition), linux = wrap(metadata, metadata.composition);
  assert.deepEqual(differences(mac, linux), []);
  for (const field of ['providerDigest', 'configDigest']) {
    assert.equal(differences(mac, wrap(metadata, { ...metadata.composition, [field]: '0'.repeat(64) })).length, 1);
  }
  const otherHost = await fixtureMetadata({ root: linuxFixture, host: host('k4') });
  assert.equal(differences(mac, wrap(otherHost, otherHost.composition)).length, 1);
});

test('only the verified Codex fallback request size follows the portable provider body', options, () => {
  const path = '/v1/codex/responses';
  function artifacts(root, uid, upgrade, corrupt = false) {
    const body = JSON.stringify({ instructions: `Work in ${root}/work. 🐈` });
    return { 'fixture.json': jsonLine({ root, uid }),
      'provider-requests.jsonl': jsonLine({ path, method: 'GET', upgrade }) + jsonLine({ path, method: 'POST', body }),
      'transcripts/1.jsonl': jsonLine({ message: { diagnostics: [{ type: 'provider_transport_failure', details: {
        phase: 'before_message_stream_start', fallbackTransport: 'sse', requestBytes: Buffer.byteLength(body) + Number(corrupt),
      } }] } }),
    };
  }
  for (const upgrade of ['refused', 'stalled']) {
    assert.deepEqual(differences(artifacts(macFixture, 501, upgrade), artifacts(linuxFixture, 1000, upgrade)), []);
    assert.equal(differences(artifacts(macFixture, 501, upgrade), artifacts(linuxFixture, 1000, upgrade, true)).length, 1);
  }
  assert.equal(differences(artifacts(macFixture, 501, 'accepted'), artifacts(linuxFixture, 1000, 'accepted')).length, 1);
});

test('a native compaction estimate stays checked against the transcript and its projected frame', options, () => {
  function artifacts(root, uid, badTranscript = false, badFrame = false) {
    const cwd = `<cwd>\n${root}/work\n</cwd>`, tokens = Math.ceil(cwd.length / 4);
    const system = { id: 'aaaaaaaa', type: 'message', parentId: null, message: { role: 'system', content: '', sections: { cwd }, timestamp: 0 } };
    const compaction = { id: 'bbbbbbbb', type: 'compaction', parentId: system.id, firstKeptEntryId: system.id, summary: 'Test',
      tokensBefore: tokens + Number(badTranscript) };
    return { 'fixture.json': jsonLine({ root, uid }), 'transcripts/1.jsonl': jsonLine(system) + jsonLine(compaction),
      'server-frames.jsonl': jsonLine({ frame: { change: { message: { id: compaction.id, entryId: compaction.id,
        customType: 'felan.compaction.v1', details: { method: 'Native', tokensBefore: tokens + Number(badFrame) } } } } }),
    };
  }
  const mac = artifacts(macFixture, 501);
  assert.deepEqual(differences(mac, artifacts(linuxFixture, 1000)), []);
  assert(differences(mac, artifacts(linuxFixture, 1000, true)).some(d => d.startsWith('transcripts/1.jsonl:')));
  assert.equal(differences(mac, artifacts(linuxFixture, 1000, false, true)).length, 1);
});
test('Linux foreground shell launch times allow a same-millisecond pending and started phase', options, () => {
  const ref = read('process-control'), key = 'server-frames.jsonl';
  const rows = ref[key].trim().split('\n').map(JSON.parse);
  const processes = rows.filter(({ frame }) => frame.change?.type === 'process.updated').map(({ frame }) => frame.change.process);
  const [pending, started, , exited] = processes;
  assert.notEqual(pending.startedAt, started.startedAt);
  pending.startedAt = started.startedAt;
  const fixture = JSON.parse(ref['fixture.json']);
  const candidate = (platform) => ({ ...ref, 'fixture.json': jsonLine({ ...fixture, platform }), [key]: rows.map(jsonLine).join('') });
  assert.deepEqual(differences(ref, candidate('linux')), []);
  assert.equal(differences(ref, candidate('darwin')).length, 1);
  exited.startedAt++;
  assert.equal(differences(ref, candidate('linux')).length, 1);
  exited.startedAt--;
  pending.startedAt++;
  assert.equal(differences(ref, candidate('linux')).length, 1);
});

test('Powerline path-dependent context requires the exact startup transcript and all five raw values', options, async () => {
  const { buildSessionProjection } = await import('../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/session-manager.js');
  const { estimateProjectedContextTokens } = await import('../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/compaction/compaction.js');
  const refs = new URL('../../session-cases/reference-packaged/', import.meta.url);
  for (const name of ['packaged-catalog', 'user-host-disabled-extension']) {
    const full = read(name, refs), key = 'server-frames.jsonl', client = 'client-frames.jsonl', transcript = 'transcripts/1.jsonl';
    const snapshot = full[key].trim().split('\n').map(JSON.parse).find(({ frame }) => frame.result?.snapshot);
    const attach = full[client].trim().split('\n').map(JSON.parse).find(({ frame }) => frame.id === snapshot.frame.re);
    // A reference names the fixture root of the slot it was recorded under. The candidate is the same capture
    // under the root a Linux container would give it, which is shorter, so every count that follows from a path changes.
    const recorded = JSON.parse(full['fixture.json']), moved = recorded.root.replace(/^\/private/, '');
    assert.notEqual(moved, recorded.root, name);
    const slug = root => `--${root.slice(1).replaceAll('/', '-')}-work--`;
    const ref = { [key]: jsonLine(snapshot), [client]: jsonLine(attach), [transcript]: full[transcript],
      'transcripts/paths.json': full['transcripts/paths.json'], 'provider-requests.jsonl': full['provider-requests.jsonl'] };
    const candidate = Object.fromEntries(Object.entries(ref).map(([file, text]) => [file,
      text.replaceAll(recorded.root, moved).replaceAll(namespace(recorded.root), namespace(moved))
        .replaceAll(slug(recorded.root), slug(moved))]));
    ref['fixture.json'] = full['fixture.json'];
    candidate['fixture.json'] = jsonLine({ ...recorded, root: moved, platform: 'linux' });
    const rows = candidate[key].trim().split('\n').map(JSON.parse);
    const presentation = rows.find(({ frame }) => frame.result?.snapshot).frame.result.snapshot.presentation;
    const context = presentation.find(({ kind }) => kind === 'view').items.find(({ id }) => id === 'context');
    const { contextWindow } = JSON.parse(context.values.data);
    const tokenStatus = presentation.find(({ key }) => key === 'powerline-context-tokens');
    const percentStatus = presentation.find(({ key }) => key === 'powerline-context-percent');
    const branch = candidate[transcript].trim().split('\n').map(JSON.parse).slice(1);
    const { tokens } = estimateProjectedContextTokens(buildSessionProjection(branch), branch);
    assert.notEqual(tokens, tokenStatus.value.value, name);
    const set = tokens => {
      const percent = tokens / contextWindow * 100;
      context.values.data = JSON.stringify({ tokens, percent, contextWindow });
      tokenStatus.value.value = tokens;
      tokenStatus.fallback = `Context: ${tokens} tokens`;
      percentStatus.value.value = percent;
      percentStatus.fallback = `Context used: ${percent}%`;
    };
    const actual = () => ({ ...candidate, [key]: rows.map(jsonLine).join('') });
    set(tokens);
    assert.deepEqual(differences(ref, actual()), [], name);
    set(tokens + 1);
    assert(differences(ref, actual()).some(line => line.startsWith(key + ':')), name);
    set(tokens);
    percentStatus.fallback = 'Context used: 0%';
    assert(differences(ref, actual()).some(line => line.startsWith(key + ':')), name);
    set(tokens);
    branch.at(-1).parentId = 'unexpected';
    candidate[transcript] = candidate[transcript].split('\n')[0] + '\n' + branch.map(jsonLine).join('');
    assert(differences(ref, actual()).some(line => line.startsWith(key + ':')), name);
  }
});

test('K7 compares exact provider bytes and headers, including Codex compression and cache affinity', options, () => {
  const key = 'provider-requests.jsonl';
  const k7 = new URL('../../session-cases/reference-k7/', import.meta.url);
  const paths = {
    'anthropic-messages': ['/v1/messages?beta=true', '/v1/messages?beta=true'],
    'codex-responses-sse': ['/v1/codex/responses', '/v1/codex/responses'],
    'openai-responses': ['/v1/responses', '/v1/responses'],
    'provider-shell-key': ['/v1/chat/completions'],
    'provider-switch': ['/v1/chat/completions', '/v1/responses'],
    'provider-unauthorized': ['/v1/chat/completions'],
  };
  for (const [id, expected] of Object.entries(paths)) {
    const raw = readFileSync(new URL(`${id}/${key}`, k7), 'utf8');
    const rows = raw.trimEnd().split('\n').map(line => JSON.parse(line));
    assert.deepEqual(rows.map(row => row.path), expected, id);
    for (const row of rows) {
      assert.equal(row.method, 'POST', id);
      assert.equal(row.headers['content-type'], 'application/json', id);
      assert(!Object.hasOwn(row.headers, 'x-api-key'), id);
      assert(!Object.hasOwn(row.headers, 'authorization'), id);
      if (row.path.endsWith('/responses')) {
        assert(row.headers['session-id'], id);
        assert.equal(row.headers['session-id'], row.headers['x-client-request-id'], id);
        assert.equal(JSON.parse(row.body).prompt_cache_key, row.headers['session-id'], id);
      }
      if (row.path === '/v1/codex/responses') {
        assert.equal(row.headers.accept, 'text/event-stream', id);
        assert.equal(row.headers['openai-beta'], 'responses=experimental', id);
        assert.equal(row.headers.originator, 'pi', id);
        assert.equal(row.headers['chatgpt-account-id'], 'fixture-account', id);
        assert.equal(row.headers['content-encoding'], 'zstd', id);
        assert.deepEqual(zstdDecompressSync(Buffer.from(row.bodyBase64, 'base64')), Buffer.from(row.body), id);
      } else {
        assert.equal(row.headers.accept, 'application/json', id);
        assert(!Object.hasOwn(row, 'bodyBase64'), id);
      }
      if (row.path === '/v1/messages?beta=true') assert.equal(row.headers['anthropic-version'], '2023-06-01', id);
    }
    const followUp = rows[1] && JSON.parse(rows[1].body);
    if (id === 'anthropic-messages') {
      const call = followUp.messages.at(-2).content[0], result = followUp.messages.at(-1).content[0];
      assert.equal(call.type, 'tool_use');
      assert.equal(result.type, 'tool_result');
      assert.equal(result.tool_use_id, call.id);
      assert.equal(result.content, 'A violet bicycle.\n');
    } else if (['openai-responses', 'codex-responses-sse'].includes(id)) {
      const [call, result] = followUp.input.slice(-2);
      assert.equal(call.type, 'function_call');
      assert.equal(result.type, 'function_call_output');
      assert.equal(result.call_id, call.call_id);
      assert.equal(result.output, 'A violet bicycle.\n');
    }
    const row = rows[0], changed = [{ ...row, body: row.body + ' ' }, { ...row, headers: { ...row.headers, accept: '*/*' } }];
    if (row.bodyBase64) changed.push({ ...row, bodyBase64: row.bodyBase64.slice(1) });
    for (const replacement of changed) {
      const candidate = [replacement, ...rows.slice(1)].map(r => JSON.stringify(r) + '\n').join('');
      assert(differences({ [key]: raw }, { [key]: candidate }).some(error => error.startsWith(key + ':')), id);
    }
  }
});
test('K4 fixtures keep the packaged service and extension order', () => {
  const readJson = p => JSON.parse(readFileSync(new URL(p, import.meta.url), 'utf8'));
  const k4 = readJson('../../session-cases/tui/host.k4.json');
  const installed = readJson('../../../original/apps/felan/src/host.json');
  assert.equal(installed.extensions.length, 26);
  assert.equal(k4.extensions.length, 25);
  assert.deepEqual(readJson('../../../crates/felan-daemon-bin/src/host.json'), installed);
  assert.deepEqual(k4.extensions, installed.extensions.filter(e => e.package !== '@felan-ai/ext-claude-code'));
  assert.deepEqual(k4.services, installed.services);
  assert.deepEqual(k4.policy, { ...installed.policy, dependencyInstalls: 'ask' });
  assert.deepEqual(k4, readJson('../../../crates/felan-daemon/src/provider/host.json'));
  // The k4 hosts were recorded before these extensions were registered. The k8 host has them.
  const later = ['mcp', 'web-access', 'browser', 'rtk-optimizer', 'insights', 'memory'];
  const hosts = {
    k4: ['antigravity', 'powerline', 'session-title', ...later],
    'k4-title': ['antigravity', 'powerline', 'session-compaction', ...later],
    k8: ['antigravity', 'powerline', 'session-title'],
  };
  for (const [host, excluded] of Object.entries(hosts)) {
    const packages = excluded.map(name => '@felan-ai/ext-' + name);
    assert.deepEqual(readJson(`../../session-cases/host.${host}.json`), {
      ...k4, extensions: k4.extensions.filter(e => !packages.includes(e.package)),
    });
  }
});
test('changing a frame, removing a SQL row or breaking a Pi parent link fails', options, () => {
  const ref = read('s02'),
    server = 'server-frames.jsonl',
    transcript = 'transcripts/1.jsonl',
    store = 'control-store.json';
  const db = JSON.parse(ref[store]);
  db.requests.pop();
  const candidate = {
    ...ref,
    [store]: JSON.stringify(db, null, 2) + '\n',
    [server]: ref[server].replace('A violet bicycle.', 'A violet car.'),
    [transcript]: ref[transcript].replace(/"parentId":"[a-f0-9]{8}"/, '"parentId":"00000000"'),
  };
  const errors = differences(ref, candidate);
  for (const file of [server, transcript, store]) assert(errors.some((e) => e.startsWith(file + ':')), file);
});
test('tree, clone and export identities agree across numbered transcripts', options, () => {
  const rows = (...list) => list.map((row) => JSON.stringify(row) + '\n').join('');
  function capture(root, child, exported, id, date) {
    const source = `/fixture/sessions/${date}_${id}.jsonl`;
    return {
      'transcripts/1.jsonl': rows({ id }, { id: root }),
      'transcripts/2.jsonl': rows({ parentSession: source }, { id: root }, { id: child, parentId: root }),
      'transcripts/paths.json': rows([source]),
      'exports/session.jsonl': rows({ id }, { id: root }, { id: exported, targetId: root }),
      'server-frames.jsonl': rows({ frame: { result: { entries: [{ id: child, parent: root }] } } }),
    };
  }
  const a = capture('aaaaaaaa', 'bbbbbbbb', 'eeeeeeee', '11111111-1111-4111-8111-111111111111', '2022-01-02T03-04-05-000Z');
  const b = capture('cccccccc', 'dddddddd', 'ffffffff', '22222222-2222-4222-8222-222222222222', '2023-02-03T04-05-06-000Z');
  assert.deepEqual(differences(a, b), []);
  for (const [file, field] of [['server-frames.jsonl', 'parent'], ['exports/session.jsonl', 'targetId'], ['transcripts/2.jsonl', 'parentId']]) {
    const candidate = { ...b, [file]: b[file].replace(`"${field}":"cccccccc"`, `"${field}":"dddddddd"`) };
    assert(differences(a, candidate).some((error) => error.startsWith(`${file}:`)));
  }
  const clone = 'transcripts/2.jsonl';
  const badPath = { ...b, [clone]: b[clone].replace('22222222-2222-4222-8222-222222222222', '33333333-3333-4333-8333-333333333333') };
  assert(differences(a, badPath).some((error) => error.startsWith(`${clone}:`)));
});
test('HTML compares the full template and embedded session data', options, () => {
  const file = 'exports/session.html';
  const template = (payload) => `<!doctype html>\n<script id="session-data" type="application/json">${payload}</script>\n`;
  const capture = (id, leafId, timestamp) => {
    const header = { id, timestamp }, entries = [{ id: leafId, timestamp, message: { content: 'Hello 🌍' } }];
    const data = JSON.stringify({ header, entries, leafId });
    return {
      [file]: template(Buffer.from(data).toString('base64')),
      'transcripts/1.jsonl': [header, ...entries].map((row) => JSON.stringify(row) + '\n').join(''),
    };
  };
  const a = capture('11111111-1111-4111-8111-111111111111', 'aaaaaaaa', 1700000000000);
  const b = capture('22222222-2222-4222-8222-222222222222', 'bbbbbbbb', 1800000000000);
  assert.deepEqual(differences(a, b), []);
  for (const html of [b[file].replace('<!doctype html>', '<!DOCTYPE html>'), b[file].trimEnd()]) {
    assert(differences(a, { ...b, [file]: html }).some((error) => error.startsWith(`${file}:`)));
  }
  const payload = JSON.parse(Buffer.from(b[file].match(/>([A-Za-z0-9+/=]+)<\/script>/)[1], 'base64'));
  const json = JSON.stringify(payload);
  for (const changed of [json.replace('Hello 🌍', 'Hello car'), json.replace('"leafId":"bbbbbbbb"', '"leafId":"cccccccc"'), json + ' ']) {
    const html = template(Buffer.from(changed).toString('base64'));
    assert(differences(a, { ...b, [file]: html }).some((error) => error.startsWith(`${file}#session-data:`)));
  }
  assert.throws(() => differences(a, { ...b, [file]: template('not base64') }), /Invalid HTML session data base64/);
  assert.throws(() => differences(a, { ...b, [file]: b[file] + b[file] }), /Expected one HTML session data block/);
});
test('queue and shell tokens preserve repeated ids and start times', options, () => {
  const [a, b] = ['11111111-1111-4111-8111-111111111111', '22222222-2222-4222-8222-222222222222'];
  const rows = (id, startedAt, change = {}) => ({
    'sample.jsonl': JSON.stringify({ id, startedAt }) + '\n' +
      JSON.stringify({ itemId: id, resourceId: `foreground:${id}`, startedAt, ...change }) + '\n',
  });
  const ref = rows(a, 1700000000000), second = 1800000000000;
  assert.deepEqual(differences(ref, rows(b, second)), []);
  for (const change of [{ itemId: a }, { resourceId: `foreground:${a}` }, { startedAt: second + 1 }]) {
    assert.equal(differences(ref, rows(b, second, change)).length, 1);
  }
});
test('frame order and line count matter', options, () => {
  const ref = read('s01'), file = 'server-frames.jsonl', lines = ref[file].trimEnd().split('\n');
  const a = [...lines];
  [a[0], a[1]] = [a[1], a[0]];
  for (const rows of [a, lines.slice(0, -1)]) {
    assert(differences(ref, { ...ref, [file]: rows.join('\n') + '\n' }).some((e) => e.startsWith(file + ':')));
  }
});

test('isolation refuses a live fixture and paths outside it', options, async () => {
  const { check, isolate, cleanup } = await import('./isolation.mjs');
  const i = isolate();
  try {
    const { compareSlot, sessionFixtureName } = await import('../compare-slot.mjs');
    const slot = compareSlot();
    assert.equal(i.root.split('/').at(-1), sessionFixtureName(slot));
    assert.equal(i.env.FELAN_COMPARE_SLOT, slot ? String(slot) : undefined);
    assert.throws(() => isolate(), { code: 'EEXIST' });
    i.env.HOME = '/tmp';
    assert.throws(() => check(i));
  } finally {
    await cleanup(i);
  }
});
test('fixture tools replace the inherited PATH and precede the offline stand-ins', options, async () => {
  const { isolate, cleanup } = await import('./isolation.mjs');
  assert.throws(() => isolate(undefined, undefined, { '../elsewhere': '1.2.3' }), /Invalid fixture executable name/);
  const i = isolate(undefined, undefined, { 'fixture-tool': '1.2.3' });
  try {
    assert.equal(i.env.PATH, `${i.root}/bin:${i.root}/offline-bin:/usr/bin:/bin`);
    assert.equal(execFileSync('fixture-tool', ['--version'], { env: i.env, encoding: 'utf8' }), 'fixture-tool 1.2.3\n');
  } finally {
    await cleanup(i);
  }
});
test('cleanup ends a detached command that still waits under the fixture', options, async () => {
  const { isolate, cleanup } = await import('./isolation.mjs');
  const i = isolate();
  let ended;
  try {
    const script = `${i.work}/wait.sh`;
    writeFileSync(script, 'until [ -f never-released ]; do /bin/sleep 0.05; done\n');
    const child = spawn('/bin/sh', [script], { cwd: i.work, detached: true, stdio: 'ignore' });
    ended = new Promise(resolve => child.once('exit', (code, signal) => resolve(signal)));
    await new Promise(resolve => child.once('spawn', resolve));
  } finally {
    await cleanup(i);
  }
  assert.equal(await ended, 'SIGKILL');
});
test('an authorization link hides its OAuth state and PKCE challenge only', options, () => {
  const ref = read('s01'), key = 'server-frames.jsonl';
  const link = (state, challenge, client = 'fixture') => ({ ...ref, [key]: ref[key] + JSON.stringify({ connection: 'a', frame: { v: 1, interaction: {
    request: { kind: 'form', form: { title: 'Authorize docs', markdown: `[Open](http://127.0.0.1:1/authorize?client_id=${client}&code_challenge=${challenge}&state=${state})` } } } } }) + '\n' });
  const a = 'A'.repeat(43), b = 'b'.repeat(43);
  assert.equal(normalized(link(a, b))[key], normalized(link(b, a))[key]);
  assert.notEqual(normalized(link(a, b))[key], normalized(link(a, b, 'other'))[key]);
  assert.notEqual(normalized(link(a, b))[key], normalized(link(a, 'short'))[key]);
});
test('an insights dashboard hides its generation time and range bounds only', options, () => {
  const ref = read('s01'), key = 'server-frames.jsonl';
  const shown = (at, { start = '2022-01-03T03:04:06.000Z', notice = 'Opened the HTML report on this host.', hint = 'felan.insights-report' } = {}) => {
    const from = new Date(Date.parse(at) - 30 * 86400000).toISOString();
    const dashboard = JSON.stringify({ generatedAt: at, range: { id: '30d', label: 'Last 30 days', from, to: at },
      notice: { level: 'info', text: notice }, sessions: { rows: [{ start }] } });
    const markdown = `# Felan Code Insights Report\n\nRange: Last 30 days (${from.slice(0, 10)} to ${at.slice(0, 10)})\n\n| ${start} |\n`;
    return { ...ref, [key]: ref[key] + JSON.stringify({ connection: 'a', frame: { v: 1, change: { type: 'presentation.updated', presentation: {
      kind: 'document', revision: 1, title: 'Session insights (Last 30 days)', markdown, data: { dashboard }, hint: { id: hint, version: '2' } } } } }) + '\n' };
  };
  const one = '2026-12-03T13:34:16.484Z', two = '2027-02-11T01:02:03.004Z';
  assert.equal(normalized(shown(one))[key], normalized(shown(two))[key]);
  assert.notEqual(normalized(shown(one))[key], normalized(shown(one, { start: '2022-01-04T03:04:06.000Z' }))[key]);
  assert.notEqual(normalized(shown(one))[key], normalized(shown(one, { notice: 'The HTML report could not be opened in the browser.' }))[key]);
  assert.notEqual(normalized(shown(one, { hint: 'other' }))[key], normalized(shown(two, { hint: 'other' }))[key]);
});
test('a UI action and its presentation name the element by the same token', options, () => {
  const ref = read('s01'), id = (n) => `ui:${n}0000000-0000-4000-8000-000000000000:element:${n}0000000-0000-4000-8000-000000000001`;
  const acted = (shown, named) => {
    const files = normalized({ ...ref,
      'server-frames.jsonl': ref['server-frames.jsonl'] + JSON.stringify({ connection: 'a', frame: { v: 1, change: { type: 'presentation.updated', presentation: { id: shown } } } }) + '\n',
      'client-frames.jsonl': ref['client-frames.jsonl'] + JSON.stringify({ connection: 'a', frame: { v: 1, id: '10000000-0000-7000-8000-000000000000', op: 'ui.action', params: { elementId: named } } }) + '\n',
    });
    return files['client-frames.jsonl'] + files['server-frames.jsonl'];
  };
  assert.equal(acted(id('a'), id('a')), acted(id('b'), id('b')));
  assert.notEqual(acted(id('a'), id('a')), acted(id('a'), id('b')));
});
test('a child session row and the row of its parent\'s streamed message compare in either write order', options, () => {
  const ref = read('execution-child-tool', new URL('../../session-cases/reference-k4/', import.meta.url)), key = 'control-store.json';
  const recorded = JSON.parse(ref[key]);
  const child = recorded.sessions.find((row) => JSON.parse(row.data).parent);
  const exchanged = (other) => {
    const store = structuredClone(recorded);
    store.sessions.find((row) => row.id === child.id).ord = other.ord;
    store.projections.find((row) => row.id === other.id).ord = child.ord;
    return { ...ref, [key]: JSON.stringify(store, null, 2) + '\n' };
  };
  const parent = JSON.parse(child.data).parent;
  const streamed = recorded.projections.find((row) => {
    const [session, key] = JSON.parse(row.id);
    return Math.abs(row.ord - child.ord) === 1 && session === parent && /^message:[0-9a-f-]{36}$/.test(key);
  });
  assert(streamed, 'The parent streamed message must be adjacent to the child session row');
  const earlier = recorded.projections.find((row) => row.ord === Math.min(child.ord, streamed.ord) - 1);
  assert(earlier, 'The transcript projection must precede the pair');
  const [session, entryKey] = JSON.parse(earlier.id);
  assert.equal(session, parent);
  assert.match(entryKey, /^message:[0-9a-f]{8}$/);
  assert.notEqual(exchanged(streamed)[key], ref[key]);
  assert.equal(normalized(exchanged(streamed))[key], normalized(ref)[key]);
  // A row read from the transcript is not written by that timer, so its order still counts.
  assert.notEqual(normalized(exchanged(earlier))[key], normalized(ref)[key]);
});
test('with memory loaded, a run\'s idle frame and its last flush compare in either order', options, () => {
  const key = 'server-frames.jsonl';
  const ref = read('web-html', new URL('../../session-cases/reference-k8/', import.meta.url));
  const rows = ref[key].trimEnd().split('\n').map((line) => JSON.parse(line));
  const at = rows.findLastIndex((row) => row.frame.change?.type === 'run.updated' && row.frame.change.run.state === 'idle');
  assert.deepEqual(rows.slice(at + 1, at + 3).map((row) => row.frame.change.type), ['message.completed', 'branch.updated']);
  const text = (list) => ({ ...ref, [key]: list.map((row) => JSON.stringify(row)).join('\n') + '\n' });
  // What the TypeScript daemon emits when the memory checkpoint outlasts the projection timer.
  const [idle, message, branch] = structuredClone(rows.slice(at, at + 3));
  const first = idle.frame.rev;
  message.frame.rev = first; branch.frame.rev = first + 1; idle.frame.rev = first + 2;
  assert.equal(branch.frame.change.history.revision, first + 2);
  branch.frame.change.history.revision = first + 1;
  const late = text([...rows.slice(0, at), message, branch, idle, ...rows.slice(at + 3)]);
  assert.notEqual(late[key], ref[key]);
  assert.deepEqual(differences(ref, late), []);
  // The frames themselves still count.
  const other = structuredClone(message);
  other.frame.change.message.role = 'user';
  assert.equal(differences(ref, text([...rows.slice(0, at), other, branch, idle, ...rows.slice(at + 3)])).length, 1);
  // A revision that does not continue the group is not renumbered away.
  const gap = structuredClone(idle);
  gap.frame.rev = first + 3;
  assert.equal(differences(ref, text([...rows.slice(0, at), message, branch, gap, ...rows.slice(at + 3)])).length, 1);
  // Without the memory command the order of the same frames is compared.
  const plain = (files) => ({ ...files, [key]: files[key].replaceAll('"name":"memory"', '"name":"memory-off"') });
  assert.equal(differences(plain(ref), plain(late)).length, 1);
});
test('a declared transport failure diagnostic hides the stack, the error text and the key position only', options, () => {
  const declared = JSON.parse(readFileSync(new URL('../../session-cases/declared-differences.json', import.meta.url)));
  const ref = read('s01'), key = 'transcripts/1.jsonl';
  const withLine = (message) => ({ ...ref, [key]: ref[key] + JSON.stringify({ type: 'message', message }) + '\n' });
  const base = { role: 'assistant', content: [], stopReason: 'stop' };
  const details = { configuredTransport: 'auto', fallbackTransport: 'sse', eventsEmitted: false };
  const failure = (error, extra = details) => [{ type: 'provider_transport_failure', error, details: extra }];
  const stack = 'Error: WebSocket error\n    at connect (file:///Users/one/checkout/a.js:1:1)';
  const ts = withLine({ ...base, diagnostics: failure({ name: 'Error', message: 'WebSocket error', stack }), responseId: 'r1' });
  const rust = withLine({ ...base, responseId: 'r1', diagnostics: failure({ name: 'Error', message: 'HTTP error: 503 Service Unavailable' }) });
  assert.equal(differences(ts, rust).length, 1);
  const used = new Set();
  assert.deepEqual(differences(ts, rust, declared, used), []);
  assert(used.has('transport-failure-diagnostic'));
  const otherDetails = withLine({ ...base, responseId: 'r1', diagnostics: failure({ name: 'Error', message: 'x' }, { ...details, eventsEmitted: true }) });
  assert.equal(differences(ts, otherDetails, declared).length, 1);
  // A recording made in another checkout has other paths in the stack. That needs no declaration.
  const moved = { ...ts, [key]: ts[key].replace('/Users/one/checkout/', '/home/two/src/') };
  assert.notEqual(moved[key], ts[key]);
  assert.deepEqual(differences(ts, moved), []);
});
test('the declared place of a Bedrock failure diagnostic leaves the diagnostic and the error text compared', options, () => {
  const declared = JSON.parse(readFileSync(new URL('../../session-cases/declared-differences.json', import.meta.url)));
  const ref = read('s01'), key = 'transcripts/1.jsonl';
  const withLine = (message) => ({ ...ref, [key]: ref[key] + JSON.stringify({ type: 'message', message }) + '\n' });
  const base = { role: 'assistant', content: [], stopReason: 'error' };
  const failure = (status) => [{ type: 'bedrock_response_failure', details: { status, errorCode: 'ValidationException' } }];
  const ts = withLine({ ...base, errorMessage: 'Validation error: x', diagnostics: failure(400), durationMs: 1 });
  const rust = withLine({ ...base, diagnostics: failure(400), errorMessage: 'Validation error: x', durationMs: 1 });
  assert.equal(differences(ts, rust).length, 1);
  const used = new Set();
  assert.deepEqual(differences(ts, rust, declared, used), []);
  assert(used.has('response-failure-diagnostic-position'));
  const otherStatus = withLine({ ...base, diagnostics: failure(500), errorMessage: 'Validation error: x', durationMs: 1 });
  assert.equal(differences(ts, otherStatus, declared).length, 1);
  const otherText = withLine({ ...base, diagnostics: failure(400), errorMessage: 'Validation error: y', durationMs: 1 });
  assert.equal(differences(ts, otherText, declared).length, 1);
  // Another kind of diagnostic keeps its place in the comparison.
  const other = (first) => withLine(first
    ? { ...base, diagnostics: [{ type: 'other' }], errorMessage: 'e' } : { ...base, errorMessage: 'e', diagnostics: [{ type: 'other' }] });
  assert.equal(differences(other(false), other(true), declared).length, 1);
});
test('declared publication batches join the requests of one session and keep every event', options, () => {
  const declared = JSON.parse(readFileSync(new URL('../../session-cases/declared-differences.json', import.meta.url)));
  const ref = read('s01'), key = 'platform-http.jsonl', path = '/rest/v1/rpc/publish_session_events';
  const publish = (session, revision, seqs) => JSON.stringify({ path, method: 'POST', headers: {},
    body: { p_session: { session, revision }, p_events: seqs.map((seq) => ({ session, seq })) } });
  const claim = JSON.stringify({ path: '/rest/v1/rpc/claim_session_commands', method: 'POST', headers: {}, body: {} });
  const file = (...lines) => ({ ...ref, [key]: lines.join('\n') + '\n' });
  const three = file(publish('a', 1, [1, 2]), publish('a', 2, [3]), publish('a', 3, [4]));
  const two = file(publish('a', 2, [1, 2, 3]), publish('a', 3, [4]));
  assert.equal(differences(three, two).length, 1);
  const used = new Set();
  assert.deepEqual(differences(three, two, declared, used), []);
  assert(used.has('publication-batches'));
  // A missing event, another last row, another session and a request in between stay differences.
  assert.equal(differences(three, file(publish('a', 3, [1, 2, 3])), declared).length, 1);
  assert.equal(differences(three, file(publish('a', 4, [1, 2, 3, 4])), declared).length, 1);
  assert.equal(differences(three, file(publish('a', 2, [1, 2, 3]), publish('b', 3, [4])), declared).length, 1);
  assert.equal(differences(three, file(publish('a', 2, [1, 2, 3]), claim, publish('a', 3, [4])), declared).length, 1);
});
test('declared differences hide only the declared values', options, () => {
  const declared = JSON.parse(readFileSync(new URL('../../session-cases/declared-differences.json', import.meta.url)));
  const ref = read('s01'), key = 'server-frames.jsonl';
  const rows = ref[key].trim().split('\n').map((l) => JSON.parse(l));
  const hello = rows.find((r) => Array.isArray(r.frame.result?.operations));
  hello.frame.result.composition.providerDigest = '0'.repeat(64);
  const candidate = { ...ref, [key]: rows.map((r) => JSON.stringify(r) + '\n').join('') };
  assert(differences(ref, candidate).some((s) => s.startsWith(key + ':')));
  const used = new Set();
  assert.deepEqual(differences(ref, candidate, declared, used), []);
  assert.deepEqual([...used], ['provider-digest']);
  const remoteIndex = hello.frame.result.operations.indexOf('session.remote');
  const [remote] = hello.frame.result.operations.splice(remoteIndex, 1);
  const missing = { ...ref, [key]: rows.map(r => JSON.stringify(r) + '\n').join('') };
  assert(differences(ref, missing, declared).some(s => s.startsWith(key + ':')));
  hello.frame.result.operations.splice(remoteIndex, 0, remote);
  hello.frame.result.operations.splice(1, 0, 'not-advertised-by-typescript');
  const extra = { ...ref, [key]: rows.map((r) => JSON.stringify(r) + '\n').join('') };
  assert(differences(ref, extra, declared).some((s) => s.startsWith(key + ':')));
  hello.frame.result.operations.splice(1, 1);
  hello.frame.result.operations.reverse();
  const outOfOrder = { ...ref, [key]: rows.map((r) => JSON.stringify(r) + '\n').join('') };
  assert(differences(ref, outOfOrder, declared).some((s) => s.startsWith(key + ':')));
  hello.frame.result.operations.reverse();
  hello.frame.result.daemonVersion = '9.9.9';
  const other = { ...ref, [key]: rows.map((r) => JSON.stringify(r) + '\n').join('') };
  assert(differences(ref, other, declared).some((s) => s.startsWith(key + ':')));
  assert.equal(applyDeclared(ref, undefined), ref);
});
test('the llama rule compares only the built-in command source in snapshot and update catalogs', options, async () => {
  const { boundedText } = await import('../../../original/apps/daemon/dist/daemon/projection.js');
  const declared = JSON.parse(readFileSync(new URL('../../session-cases/declared-differences.json', import.meta.url)));
  const ref = read('llama-discovered-models', new URL('../../session-cases/reference-k16/', import.meta.url));
  const key = 'server-frames.jsonl', inline = '<inline:@felan-ai/felan/providers/llama>';
  const rows = ref[key].trim().split('\n').map((line) => JSON.parse(line));
  const commands = rows.flatMap(({ frame }) => [
    ...(frame.result?.snapshot?.catalog.commands ?? []), ...(frame.change?.catalog?.commands ?? []),
  ]).filter((command) => command.name === 'llama');
  assert.equal(commands.length, 3);
  const candidate = (checkout) => ({ ...ref, [key]: rows.map(jsonLine).join(''),
    ...(checkout && { 'fixture.json': jsonLine({ ...JSON.parse(ref['fixture.json']), checkout }) }) });
  const modulePath = '/apps/felan/dist/providers/llama/extension.js';
  for (const checkout of ['/work', `/tmp/${'é'.repeat(58)}`]) {
    const source = `${checkout}${modulePath}`;
    for (const command of commands) command.source = boundedText(source, 128);
    assert.deepEqual(differences(ref, candidate(checkout)), []);
    commands[0].source = boundedText(`${checkout}/other${modulePath}`, 128);
    assert.equal(differences(ref, candidate(checkout)).length, 1);
  }
  for (const command of commands) command.source = inline;
  const used = new Set();
  assert.equal(differences(ref, candidate()).length, 1);
  assert.deepEqual(differences(ref, candidate(), declared, used), []);
  assert(used.has('llama-command-source'));
  const command = commands[0];
  command.source = 'unrecognized source';
  assert.equal(differences(ref, candidate(), declared).length, 1);
  command.source = inline;
  command.description = 'different description';
  assert.equal(differences(ref, candidate(), declared).length, 1);
  command.scope = 'project';
  const frame = JSON.parse(applyDeclared(candidate(), declared)[key].split('\n')[2]).frame;
  assert.equal(frame.result.snapshot.catalog.commands.find(({ name }) => name === 'llama').source, inline);
});
test('the response failure rule leaves out only the stack of a pi-messages failure', options, () => {
  const declared = JSON.parse(readFileSync(new URL('../../session-cases/declared-differences.json', import.meta.url)));
  const ref = read('k12-radius-error', new URL('../../session-cases/reference-k12/', import.meta.url));
  const key = 'transcripts/1.jsonl';
  const edit = (change) => ({ ...ref, [key]: ref[key].split('\n').map((line) => {
    if (!line.includes('pi_messages_response_failure')) return line;
    const row = JSON.parse(line);
    for (const diagnostic of row.message.diagnostics) change(diagnostic);
    return JSON.stringify(row);
  }).join('\n') });
  const withoutStack = edit((diagnostic) => { delete diagnostic.error.stack; });
  const used = new Set();
  assert(differences(ref, withoutStack).length > 0);
  assert.deepEqual(differences(ref, withoutStack, declared, used), []);
  assert(used.has('response-failure-stack'));
  // The rest of the error and of the failure is still compared.
  assert(differences(ref, edit((diagnostic) => { delete diagnostic.error.stack; diagnostic.error.code = 'other'; }), declared).length > 0);
  assert(differences(ref, edit((diagnostic) => { delete diagnostic.error.stack; diagnostic.details.status = 500; }), declared).length > 0);
});
test('the Ultra rule drops only that provider from a list of setup providers', options, () => {
  const declared = JSON.parse(readFileSync(new URL('../../session-cases/declared-differences.json', import.meta.url)));
  const ref = read('setup-status', new URL('../../session-cases/reference-k7b/', import.meta.url));
  const key = 'server-frames.jsonl';
  const rows = ref[key].trim().split('\n').map((line) => JSON.parse(line));
  const lists = rows.map(({ frame }) => frame.result?.providers).filter((list) => list?.some(({ id }) => id === 'google-ai-ultra'));
  assert(lists.length > 0);
  const without = (edit) => ({ ...ref, [key]: rows.map(({ connection, frame }) => {
    const providers = frame.result?.providers;
    if (!providers?.some(({ id }) => id === 'google-ai-ultra')) return jsonLine({ connection, frame });
    return jsonLine({ connection, frame: { ...frame, result: { ...frame.result, providers: edit(providers) } } });
  }).join('') });
  const dropped = without((providers) => providers.filter(({ id }) => id !== 'google-ai-ultra'));
  const used = new Set();
  assert(differences(ref, dropped).length > 0);
  assert.deepEqual(differences(ref, dropped, declared, used), []);
  assert(used.has('ultra-setup-provider'));
  // Another provider that is missing, or one in another place, is still a difference.
  const other = without((providers) => providers.filter(({ id }) => id !== 'google-ai-ultra').slice(1));
  assert(differences(ref, other, declared).length > 0);
  const moved = without((providers) => { const rest = providers.filter(({ id }) => id !== 'google-ai-ultra'); return [...rest.slice(1), rest[0]]; });
  assert(differences(ref, moved, declared).length > 0);
});
test('the client build probe rule drops only a status request that follows hello on the real client', options, () => {
  const declared = JSON.parse(readFileSync(new URL('../../session-cases/declared-differences.json', import.meta.url)));
  const ref = read('s09'), client = 'client-frames.jsonl', server = 'server-frames.jsonl';
  assert.deepEqual(applyDeclared(ref, declared)[client], ref[client]);
  const rows = ref[client].trim().split('\n').map((l) => JSON.parse(l));
  const replies = ref[server].trim().split('\n').map((l) => JSON.parse(l));
  const probe = { connection: 'cli1', frame: { v: 1, id: '11111111-1111-4111-8111-111111111111', op: 'host.status', params: {} } };
  const status = replies.find((r) => r.frame.result?.active);
  const reply = { connection: 'cli1', frame: { ...status.frame, re: probe.frame.id } };
  const text = (list) => list.map((r) => JSON.stringify(r) + '\n').join('');
  const withProbe = { ...ref, [client]: text([rows[0], probe, ...rows.slice(1)]), [server]: text([replies[0], reply, ...replies.slice(1)]) };
  assert(differences(ref, withProbe).length > 0);
  const used = new Set();
  assert.deepEqual(differences(ref, withProbe, declared, used), []);
  assert(used.has('client-build-probe'));
  const late = { ...ref, [client]: text([...rows.slice(0, 2), probe, ...rows.slice(2)]) };
  assert(differences(ref, late, declared).some((s) => s.startsWith(client + ':')));
  const driver = { ...probe, connection: 'a' };
  const onDriver = { ...ref, [client]: text([rows[0], driver, ...rows.slice(1)]) };
  assert(differences(ref, onDriver, declared).some((s) => s.startsWith(client + ':')));
});

test('compaction and branch pointers must refer to the same recorded entries', options, () => {
  const file = 'transcripts/1.jsonl';
  for (const [id, field] of [['compact-manual', 'firstKeptEntryId'], ['compact-branch', 'fromId']]) {
    const ref = read(id);
    const before = ref[file];
    const wrong = JSON.parse(before.trimEnd().split('\n')[1]).id;
    const after = before.replace(new RegExp(`"${field}":"[a-f0-9]{8}"`), `"${field}":"${wrong}"`);
    assert.notEqual(after, before);
    assert(differences(ref, { ...ref, [file]: after }).some(error => error.startsWith(file + ':')));
  }
});

test('memory projection replaces only the generated UUID in the transcript and its provider message', options, () => {
  const first = '01a23c75-fa7e-73e4-aca7-c1454e84e574';
  const second = '01a23c75-ff94-7467-bede-4d5b03256a51';
  function capture(id, { text = 'Read', referenced = id, system = 'System prompt', generated = true } = {}) {
    const path = `/fixture/agent/storage/sessions/${referenced}/.memory/pages/<area>/index.md`;
    const content = `<memory>\n${text} ${path}\n</memory>`;
    const message = { type: 'custom_message', customType: 'felan-memory-context', content };
    return {
      'transcripts/1.jsonl': JSON.stringify({ type: 'session', id }) + '\n' + JSON.stringify(message) + '\n',
      'transcripts/paths.json': JSON.stringify([generated ? `sessions/2026-12-03T15-11-00-000Z_${id}.jsonl` : 'sessions/fixture.jsonl']) + '\n',
      'provider-requests.jsonl': JSON.stringify({ body: JSON.stringify({ messages: [
        { role: 'system', content: system },
        { role: 'user', content: [{ type: 'text', text: content }] },
      ] }) }) + '\n',
    };
  }
  const ref = capture(first);
  assert.deepEqual(differences(ref, capture(second)), []);
  assert.equal(differences(ref, capture(second, { text: 'Write' })).length, 2);
  assert.equal(differences(ref, capture(second, { referenced: first })).length, 2);
  assert.equal(differences(ref, capture(second, { system: 'Other prompt' })).length, 1);
  assert.equal(differences(capture(first, { generated: false }), capture(second, { generated: false })).length, 2);
});

test('retained memory run clocks and UUIDs do not hide changes to the checkpoint or prompt', options, () => {
  const first = ['01a23cb4-d8f9-76c1-ad22-5c951ef273de', '16:20:14.713', '16:20:14.714', '16:20:14.908'];
  const second = ['01a23cb4-df61-771d-b95b-a7116176e35e', '16:20:16.353', '16:20:16.353', '16:20:16.546'];
  const journal = 'transcripts/1.jsonl', manifest = 'memory/run/manifest.json';
  const provider = 'provider-requests.jsonl', paths = 'transcripts/paths.json';
  function run([id, created, start, finish], { leafId = 'ab12bc36', workspace = id, prompt = 'Instructions' } = {}) {
    const iso = time => `2026-12-03T${time}Z`;
    const sessionFile = `${iso(created).replaceAll(/[:.]/g, '-')}_${id}.jsonl`;
    const cwd = `<cwd>\n/fixture/agent/memory/v1/projects/${'0'.repeat(64)}/runs/${workspace}/workspace\n</cwd>`;
    const data = { kind: 'memory', version: 1, sessionId: id, sessionFile, startedAt: iso(start), finishedAt: iso(finish), checkpoints: [{ leafId }] };
    const lines = rows => rows.map(row => JSON.stringify(row) + '\n').join('');
    return {
      [paths]: JSON.stringify([`sessions/memory/${sessionFile}`]) + '\n',
      [journal]: lines([{ type: 'session', id, timestamp: iso(created) },
        { type: 'custom', customType: 'felan-memory-run', data }, { type: 'message', message: { role: 'system', content: '', sections: { cwd } } }]),
      [manifest]: JSON.stringify(data, null, 2) + '\n',
      [provider]: lines([{ body: JSON.stringify({ messages: [{ role: 'system', content: `${prompt}\n\n${cwd}` }] }) }]),
    };
  }
  const ref = run(first);
  assert.deepEqual(differences(ref, run(second)), []);
  assert.equal(differences(ref, run(second, { leafId: 'ab12bc35' })).length, 2);
  assert.equal(differences(ref, run(second, { workspace: first[0] })).length, 2);
  assert.equal(differences(ref, run(second, { prompt: 'Other instructions' })).length, 1);
  const stop = ref[manifest].replace('16:20:14.908', 'fixed value');
  assert.equal(differences(ref, { ...ref, [manifest]: stop }).length, 1);
  const differentPath = ref[paths].replace('sessions/memory/', 'sessions/other/');
  assert(differences(ref, { ...ref, [paths]: differentPath }).some(diff => diff.startsWith(paths)));
});

test('packaged session denies installers and shadows inherited model CLIs', { ...options, timeout: 25000 }, async t => {
  const { createLocalSession, logText, offlineProbe } = await import('../offline-probe.mjs');
  const { fixtureTools } = await import('./fixture-tools.mjs');
  const { cleanup, daemon, isolate, stop } = await import('./isolation.mjs');
  const { provider } = await import('./provider.mjs');
  const { join } = await import('node:path');
  const probe = await offlineProbe(t);
  const i = isolate('jsonl', 'packaged');
  let model, running;
  try {
    const bin = join(i.root, 'test-installer');
    fixtureTools(bin, probe.tools);
    i.env.PATH = `${bin}:${i.env.PATH}`;
    delete i.env.PI_OFFLINE;
    model = await provider(i, [], [], 'packaged');
    running = await daemon(i);
    const logs = await createLocalSession(i.directory, i.work);
    await stop(running.child);
    assert.equal(i.env.FELAN_DEPENDENCY_INSTALLS, 'deny');
    probe.verify(i.env.HOME, logs + running.child.stderrText + logText(join(i.directory, 'runtime/stderr.log')));
  } finally { model?.close(); await cleanup(i); }
});

test('the packaged host runs a scenario agy stub before the offline stand-in', { ...options, timeout: 25000 }, async t => {
  const { createLocalSession, logText, offlineProbe } = await import('../offline-probe.mjs');
  const { cleanup, daemon, isolate, stop } = await import('./isolation.mjs');
  const { provider } = await import('./provider.mjs');
  const { join } = await import('node:path');
  const probe = await offlineProbe(t);
  const agy = fileURLToPath(new URL('../../session-cases/scenarios-packaged/antigravity/agy.mjs', import.meta.url));
  const quote = value => `'${value.replaceAll("'", "'\\''")}'`;
  const i = isolate('jsonl', 'packaged', { ...probe.tools, agy: { script: `exec ${quote(process.execPath)} ${quote(agy)} "$@"` } });
  let model;
  try {
    delete i.env.PI_OFFLINE;
    model = await provider(i, [], [], 'packaged');
    const running = await daemon(i);
    const logs = await createLocalSession(i.directory, i.work, { antigravity: true });
    await stop(running.child);
    assert.match(readFileSync(join(i.agent, 'agy-trace.jsonl'), 'utf8'), /"probe":"models"/);
    probe.verify(i.env.HOME, logs + running.child.stderrText + logText(join(i.directory, 'runtime/stderr.log')));
  } finally { model?.close(); await cleanup(i); }
});
