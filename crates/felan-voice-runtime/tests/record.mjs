import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, readFile, realpath, rm, chmod, lstat, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { EventEmitter, once } from 'node:events';
import { registerHooks } from 'node:module';
import { createConnection, createServer } from 'node:net';

if (process.version !== 'v22.23.4') throw new Error('Node 22.23.4 is required');
const root = await mkdtemp('/tmp/felan-voice-runtime-record-');
const oldEnvironment = Object.fromEntries(['HOME', 'FELAN_AGENT_DIR', 'TMPDIR', 'FELAN_DEPENDENCY_INSTALLS'].map(key => [key, process.env[key]]));
Object.assign(process.env, { HOME: join(root, 'home'), FELAN_AGENT_DIR: join(root, 'agent'), TMPDIR: root, FELAN_DEPENDENCY_INSTALLS: 'deny' });
const platform = process.platform;
const cases = [];
const normalize = value => JSON.parse(JSON.stringify(value).replaceAll(root, '$ROOT').replace(/\.launch-[A-Za-z0-9]{6}(?=')/gu, '.launch-$TOKEN'));
const add = (kind, name, input, expected) => cases.push(normalize({ kind, name, input, expected }));
const result = async fn => {
  try { const value = await fn(); return value === undefined ? { undefined: true } : { value }; }
  catch (error) { return { error: error instanceof Error ? error.message : String(error) }; }
};
const original = pathToFileURL(`${await realpath(new URL('../../../original/apps/felan/dist/', import.meta.url))}/`);
const load = path => import(new URL(path, original));
const setPlatform = value => Object.defineProperty(process, 'platform', { value });

try {
  const settings = await load('voice/settings.js');
  const contracts = await load('voice/contracts.js');
  const endpoint = await load('voice/control/endpoint.js');
  const focus = await load('voice/terminal-focus.js');
  const live = { provider: 'openai-codex', id: 'gpt-live', label: 'GPT-Live', login: 'Codex', billing: 'plan', available: true, voices: ['alloy', 'cove'], defaultVoice: 'alloy' };
  const other = { ...live, provider: 'openai', id: 'other', label: 'Other', billing: 'api', voices: ['marin'] };
  delete other.defaultVoice;
  const signedOut = { ...other, id: 'signed-out', available: false, reason: 'Sign in first.' };
  const models = [live, other, signedOut];
  const saved = { model: 'openai-codex/gpt-live', voice: 'cove', key: 'f9', updates: 'immediate' };
  const updates = [
    ['partial-language', saved, { language: 'bg' }],
    ['clear-language-voice', { ...saved, language: 'bg' }, { language: null, voice: null, updates: 'after-you-speak' }],
    ['model-drops-voice', saved, { model: 'openai/other' }],
    ['model-keeps-compatible-voice', saved, { model: 'openai-codex/gpt-live' }],
    ['unpinned-language-and-voice', undefined, { language: 'de', voice: 'cove' }],
    ['unknown-model', undefined, { model: 'openai/missing' }],
    ['signed-out-model', undefined, { model: 'openai/signed-out' }],
    ['saved-signed-out-model', { model: 'openai/signed-out', voice: 'marin' }, { updates: 'after-you-speak' }],
    ['reselect-saved-signed-out-model', { model: 'openai/signed-out' }, { model: 'openai/signed-out' }],
    ['unknown-voice', undefined, { voice: 'marin' }],
    ['unknown-language', undefined, { language: 'xx' }],
    ['unknown-model-before-language', undefined, { model: 'openai/missing', language: 'xx' }],
    ['unavailable-model-before-language', undefined, { model: 'openai/signed-out', language: 'xx' }],
    ['unknown-voice-before-language', undefined, { voice: 'marin', language: 'xx' }],
    ['unknown-language-after-valid-voice', saved, { voice: 'alloy', language: 'xx' }],
    ['unknown-model-before-invalid-updates', undefined, { model: 'missing', updates: 'invalid' }],
    ['unknown-voice-before-invalid-updates', undefined, { voice: 'missing', updates: 'invalid' }],
    ['unknown-language-before-invalid-updates', undefined, { language: 'xx', updates: 'invalid' }],
    ['unknown-model-before-invalid-voice', undefined, { model: 'missing', voice: 123 }],
    ['invalid-voice-with-known-model', saved, { voice: 123 }],
    ['null-updates-preserve-saved', saved, { updates: null }],
    ['null-updates-unpinned', undefined, { updates: null }],
    ['drop-stale-voice', { model: 'openai/missing', voice: 'cove' }, { language: 'en' }],
    ['empty-update', undefined, {}],
    ['unavailable-without-reason', undefined, { model: 'openai/offline' }],
    ['empty-voice', saved, { voice: '' }],
    ['clear-unpinned', undefined, { voice: null, language: null }],
  ];
  for (const [name, config, update] of updates) {
    const catalog = name === 'unavailable-without-reason' ? [...models, { ...other, id: 'offline', available: false }] : models;
    add('settings.update', name, { config, models: catalog, update }, await result(() => settings.applyVoiceSettingsUpdate(config, catalog, update)));
  }
  for (const os of ['darwin', 'linux', 'win32']) {
    setPlatform(os);
    for (const [name, config, catalog] of [
      ['first-available', undefined, [signedOut, live, other]],
      ['saved-unavailable', { model: 'openai/signed-out', voice: 'marin', key: 'right-option', language: 'bg', updates: 'after-you-speak' }, models],
      ['saved-unknown', { model: 'missing/model' }, models],
      ['fallback-with-options', { key: 'f10', voice: 'marin', language: 'de', updates: 'after-you-speak' }, models],
      ['invalid-model-falls-back', { model: 'invalid' }, models],
      ['no-models', undefined, []],
      ['no-available-models', undefined, [signedOut]],
      ['no-available-or-reason', undefined, [{ ...other, available: false }]],
    ]) add('settings.resolve', `${os}-${name}`, { platform: os, config, models: catalog }, await result(() => settings.resolveVoiceSettings(config, catalog)));
  }
  setPlatform(platform);
  add('settings.choices', 'catalog-with-signed-out', { models: [live, signedOut] }, await result(() => settings.voiceChoices([live, signedOut])));
  for (const id of [undefined, 'bg', 'en', 'zh', 'xx', 'Bulgarian']) add('settings.language', id ?? 'unset', { id }, await result(() => settings.voiceLanguageLabel(id)));
  const cwd = process.cwd();
  process.chdir('/tmp');
  for (const os of ['darwin', 'linux', 'win32']) {
    setPlatform(os);
    const limit = os === 'darwin' ? 103 : 107;
    for (const [name, agentDir] of [
      ['short', '/tmp/voice-runtime-agent'], ['relative', '../voice-runtime-agent'],
      ['nul', '/tmp/a\0b'], ['long', '/tmp/' + 'long-'.repeat(30)],
      ['at-limit', '/tmp/' + 'a'.repeat(limit - '/tmp//voice/control.sock'.length)],
      ['over-limit', '/tmp/' + 'a'.repeat(limit - '/tmp//voice/control.sock'.length + 1)],
      ['unicode-byte-limit', '/tmp/' + 'é'.repeat(46)],
    ]) add('endpoint', `${os}-${name}`, { platform: os, agentDir, cwd: process.cwd(), tmpdir: '$ROOT' }, await result(() => endpoint.voiceEndpoint(agentDir)));
  }
  setPlatform(platform);
  for (const [name, temporary] of [
    ['relative-temporary', 'voice-temp'],
    ['dot-components-temporary', '/tmp/' + 'unused/'.repeat(20) + '../'.repeat(20) + 'voice-temp'],
  ]) {
    process.env.TMPDIR = temporary;
    const agentDir = '/tmp/' + 'long-'.repeat(30);
    add('endpoint', name, { platform, agentDir, cwd: process.cwd(), tmpdir: temporary }, await result(() => endpoint.voiceEndpoint(agentDir)));
  }
  process.env.TMPDIR = root;
  process.chdir(cwd);
  setPlatform(platform);
  for (const data of ['\x1b[I', '\x1b[O', '', 'x', '\x1b[I\x1b[O', '\x1b[Ix', '\x1b[?1004h', '\x1b[?1004l']) add('focus.parse', JSON.stringify(data), { data }, await result(() => focus.terminalFocus(data)));
  {
    const effects = [];
    let input;
    const terminal = { columns: 80, start(onInput, onResize) { effects.push(['start', this === terminal]); input = onInput; onResize(); }, write(data) { effects.push(['write', data, this === terminal]); }, stop() { effects.push(['stop', this === terminal]); } };
    const observed = focus.observeTerminalFocus(terminal, value => effects.push(['focus', value]));
    observed.start(data => effects.push(['input', data]), () => effects.push(['resize']));
    for (const data of ['x', '\x1b[I', '\x1b[O', '\x1b[I\x1b[O']) input(data);
    observed.write(focus.ENABLE_FOCUS_REPORTING); observed.write(focus.DISABLE_FOCUS_REPORTING); observed.stop();
    effects.push(['columns', observed.columns]);
    add('focus.observe', 'intercepts-before-input-and-binds-methods', { input: ['x', '\x1b[I', '\x1b[O', '\x1b[I\x1b[O'] }, { effects });
  }

  const { createVoiceBroker } = await load('voice/broker.js');
  const offer = { provider: 'openai-codex', model: 'gpt-live-1.1-codex', offer: 'test offer', instructions: 'Speak plainly' };
  const route = { provider: 'openai-codex', instructions: 'Route requests', tools: [{ type: 'function', name: 'list_sessions', description: 'List sessions', parameters: { type: 'object' } }], input: [{ type: 'message', role: 'user', text: 'What are my agents doing?' }] };
  for (const script of [
    { name: 'connect-distinct-ids', method: 'connect', params: offer, repeat: 2, reply: { outcome: 'accepted', result: { answer: 'test answer' } } },
    { name: 'route-success', method: 'route', params: route, reply: { outcome: 'accepted', result: { output: [{ type: 'function_call', callId: 'call-1', name: 'list_sessions', arguments: '{}' }] } } },
    ...['rejected', 'indeterminate'].map(outcome => ({ name: `connect-${outcome}`, method: 'connect', params: offer, reply: { outcome, error: { code: 'unavailable', message: 'Daemon message', retryable: false } } })),
    { name: 'invalid-empty-offer', method: 'connect', params: { ...offer, offer: '' } },
    { name: 'invalid-empty-route', method: 'route', params: { ...route, input: [] } },
    { name: 'connect-already-aborted', method: 'connect', params: offer, abort: 'before' },
    { name: 'route-already-aborted', method: 'route', params: route, abort: 'before' },
    { name: 'connect-aborted-pending', method: 'connect', params: offer, abort: 'pending' },
    { name: 'route-aborted-pending', method: 'route', params: route, abort: 'pending' },
  ]) {
    const effects = [];
    const ids = new Set();
    let reply;
    const broker = createVoiceBroker({ request(operation, params, options) {
      effects.push(['request', operation, params, ...(options ? [{ idIsUuidV7: /^[\da-f]{8}-[\da-f]{4}-7[\da-f]{3}-[89ab][\da-f]{3}-[\da-f]{12}$/u.test(options.id), idIsNew: !ids.has(options.id) }] : [])]);
      if (options) ids.add(options.id);
      return script.abort === 'pending' ? new Promise(resolve => { reply = resolve; }) : Promise.resolve(script.reply);
    } });
    for (let i = 0; i < (script.repeat ?? 1); i++) {
      const controller = new AbortController();
      if (script.abort === 'before') controller.abort(new Error('Call ended'));
      const pending = broker[script.method](script.params, controller.signal);
      if (script.abort === 'pending') controller.abort(new Error('Call ended'));
      effects.push(['result', await result(() => pending)]);
      if (reply) { reply({ outcome: 'accepted', result: { answer: 'Late answer', output: [] } }); await Promise.resolve(); }
    }
    add('broker', script.name, script, { effects });
  }

  const control = await load('voice/control/index.js');
  const wire = await load('voice/control/protocol.js');
  const initial = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [] };
  const changed = { phase: 'speaking', mode: 'call', micMuted: false, focus: 'one', notice: 'ready', settings: { provider: 'openai-codex', model: 'gpt-live', key: 'f8', voice: 'alloy', updates: 'after-you-speak' }, sessions: [{ session: 'one', title: 'Session', state: 'working', detail: 'Details' }], captions: [{ id: 'one', text: 'Hi 👋\nHello', speaker: 'felan', final: true }] };
  async function socketCase(name, input, run) {
    const agentDir = await mkdtemp(join(root, 'socket-'));
    const effects = [];
    const event = new EventEmitter();
    const listeners = new Set();
    const handles = [];
    const servers = [];
    let current = initial;
    const engine = { status: () => current, dispatch(command) { effects.push(['dispatch', command]); event.emit('change'); }, onStatus(listener) { listeners.add(listener); return () => listeners.delete(listener); }, async close() { effects.push(['engine.close']); } };
    const wait = predicate => {
      if (predicate()) return Promise.resolve();
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => { event.off('change', check); reject(new Error(`Unresolved socket barrier: ${name}`)); }, 10_000);
        function check() { if (predicate()) { clearTimeout(timer); event.off('change', check); resolve(); } }
        event.on('change', check);
      });
    };
    const serve = async options => {
      const server = await control.serveVoiceControl(engine, { agentDir, ...options }); servers.push(server);
      server.onClients(count => { effects.push(['clients', count]); event.emit('change'); });
      return server;
    };
    const connect = async () => { const client = await control.connectVoiceControl({ agentDir }); if (client) handles.push(client); return client; };
    try { await run({ agentDir, effects, engine, listeners, wait, serve, connect, update(status) { current = status; for (const listener of listeners) listener(status); }, handles }); }
    finally { for (const handle of handles.reverse()) await handle.close(); for (const server of servers.reverse()) await server.close(); await rm(agentDir, { recursive: true, force: true }); }
    add('control', name, input, { effects });
  }
  await socketCase('all-commands-and-status', { commands: [
    ...['down', 'up', 'tap', 'cancel'].map(action => ({ type: 'key', action })), { type: 'window', focused: true }, { type: 'window', focused: false },
    { type: 'call.start' }, { type: 'call.end' }, { type: 'focus', session: 'one' }, { type: 'focus' },
    { type: 'settings', settings: { model: 'openai-codex/gpt-live', voice: null, language: 'bg', updates: 'immediate' } }, { type: 'settings', settings: { language: null } }, { type: 'shutdown' },
  ], status: changed }, async f => {
    f.effects.push(['absent', (await f.connect()) === undefined]);
    const server = await f.serve();
    const client = await f.connect();
    f.effects.push(['initial', client.status()]);
    const received = new Promise(resolve => { const stop = client.onStatus(status => { stop(); resolve(status); }); });
    f.update(changed); f.effects.push(['updated', await received]);
    const commands = [
      ...['down', 'up', 'tap', 'cancel'].map(action => ({ type: 'key', action })), { type: 'window', focused: true }, { type: 'window', focused: false },
      { type: 'call.start' }, { type: 'call.end' }, { type: 'focus', session: 'one' }, { type: 'focus' },
      { type: 'settings', settings: { model: 'openai-codex/gpt-live', voice: null, language: 'bg', updates: 'immediate' } }, { type: 'settings', settings: { language: null } }, { type: 'shutdown' },
    ];
    for (const command of commands) client.dispatch(command);
    await f.wait(() => f.effects.filter(effect => effect[0] === 'dispatch').length === commands.length);
    await client.close(); await f.wait(() => server.clients() === 0);
  });
  await socketCase('aggregate-focus-and-held-key-disconnect', { reports: [['a', false, true, true], ['b', true], ['a', false], ['b', false], ['a', true], ['b', true]], disconnect: ['a', 'b'] }, async f => {
    const server = await f.serve(); const a = await f.connect(); const b = await f.connect();
    let marker = 0;
    for (const [client, states] of [[a, [false, true, true]], [b, [true]], [a, [false]], [b, [false]], [a, [true]], [b, [true]]]) {
      for (const focused of states) client.dispatch({ type: 'window', focused });
      const session = `barrier-${marker++}`; client.dispatch({ type: 'focus', session });
      await f.wait(() => f.effects.some(effect => effect[0] === 'dispatch' && effect[1].session === session));
    }
    a.dispatch({ type: 'key', action: 'down' });
    await f.wait(() => f.effects.some(effect => effect[0] === 'dispatch' && effect[1].action === 'down'));
    await a.close(); await f.wait(() => server.clients() === 1);
    await b.close(); await f.wait(() => server.clients() === 0);
  });
  for (const actions of [['down', 'up'], ['down', 'cancel'], ['tap']]) await socketCase(`key-disconnect-${actions.join('-')}`, { actions }, async f => {
    const server = await f.serve(); const client = await f.connect();
    for (const action of actions) client.dispatch({ type: 'key', action });
    await f.wait(() => f.effects.filter(effect => effect[0] === 'dispatch').length === actions.length);
    await client.close(); await f.wait(() => server.clients() === 0);
  });
  for (const [name, hello, frame] of [
    ['missing-hello', false, '{"type":"command","command":{"type":"shutdown"}}\n'],
    ['wrong-protocol', false, '{"type":"hello","protocol":2}\n'],
    ['invalid-json', true, '{\n'], ['invalid-utf8', true, [255, 10]],
    ['unknown-command', true, '{"type":"command","command":{"type":"other"}}\n'],
    ['extra-command-field', true, '{"type":"command","command":{"type":"call.end","session":"one"}}\n'],
    ['invalid-key-action', true, '{"type":"command","command":{"type":"key","action":false}}\n'],
    ['missing-window-focus', true, '{"type":"command","command":{"type":"window"}}\n'],
    ['invalid-window-focus', true, '{"type":"command","command":{"type":"window","focused":"true"}}\n'],
    ['extra-window-field', true, '{"type":"command","command":{"type":"window","focused":true,"session":"one"}}\n'],
    ['oversized-unterminated', true, { repeat: 'x', bytes: 262144 }],
  ]) await socketCase(name, { hello, frame }, async f => {
    const server = await f.serve(); const kept = await f.connect();
    const raw = createConnection(endpoint.voiceEndpoint(f.agentDir).path); raw.on('error', () => {}); raw.resume();
    const closed = once(raw, 'close');
    try {
      await once(raw, 'connect');
      if (hello) { raw.write(wire.HELLO); await f.wait(() => server.clients() === 2); }
      raw.write(Array.isArray(frame) ? Buffer.from(frame) : typeof frame === 'string' ? frame : Buffer.alloc(frame.bytes, frame.repeat));
      await closed; await f.wait(() => server.clients() === 1);
      f.effects.push(['raw.destroyed', raw.destroyed]);
      const received = new Promise(resolve => { const stop = kept.onStatus(status => { stop(); resolve(status); }); });
      f.update(changed); f.effects.push(['survivor.status', await received]);
    } finally { raw.destroy(); }
    await kept.close(); await f.wait(() => server.clients() === 0);
  });
  await socketCase('concurrent-owners-and-restart', {}, async f => {
    const results = await Promise.allSettled([f.serve(), f.serve()]);
    f.effects.push(['race', { owners: results.filter(value => value.status === 'fulfilled').length, errors: results.filter(value => value.status === 'rejected').map(value => value.reason.message) }]);
    const client = await f.connect(); f.effects.push(['winner.status', client.status()]);
    f.effects.push(['later-owner', await result(() => f.serve())]);
    await client.close();
    const owner = results.find(value => value.status === 'fulfilled').value;
    await f.wait(() => owner.clients() === 0); await owner.close();
    const restarted = await f.serve(); const reconnected = await f.connect();
    f.effects.push(['restarted.status', reconnected.status()]);
    await reconnected.close(); await f.wait(() => restarted.clients() === 0);
  });
  await socketCase('lost-engine-final-status', { status: changed }, async f => {
    const server = await f.serve(); const kept = await f.connect(); const own = await f.connect();
    const received = new Promise(resolve => { const stop = kept.onStatus(status => { stop(); resolve(status); }); });
    f.update(changed); await received;
    let ownLost = false; void own.lost.then(() => { ownLost = true; });
    await own.close(); await f.wait(() => server.clients() === 1);
    const statuses = []; kept.onStatus(status => statuses.push(status));
    await server.close(); await kept.lost;
    f.effects.push(['lost.statuses', statuses], ['lost.current', kept.status()], ['self-close-lost', ownLost]);
  });
  await socketCase('ordinary-file-is-preserved', { content: 'keep' }, async f => {
    const location = endpoint.voiceEndpoint(f.agentDir);
    await mkdir(location.directory, { mode: 0o700 }); await writeFile(location.path, 'keep');
    for (const [label, fn] of [['serve', () => f.serve()], ['connect', () => f.connect()]]) {
      const observed = await result(fn);
      f.effects.push([label, { ...observed, ...(observed.error ? { error: observed.error.replaceAll(f.agentDir, '$AGENT') } : {}) }]);
    }
    f.effects.push(['content', await readFile(location.path, 'utf8')]);
  });
  for (const [name, hello, status] of [
    ['malformed-status', { type: 'hello', protocol: 1 }, { type: 'status', status: { phase: 'listening' } }],
    ['wrong-server-hello', { type: 'hello', protocol: 2 }, { type: 'status', status: initial }],
  ]) await socketCase(name, { hello, status }, async f => {
    const location = endpoint.voiceEndpoint(f.agentDir); await mkdir(location.directory, { mode: 0o700 });
    const sockets = new Set();
    const raw = createServer(socket => {
      sockets.add(socket); socket.on('error', () => {}); socket.once('close', () => sockets.delete(socket));
      socket.write(`${JSON.stringify(hello)}\n${JSON.stringify(status)}\n`);
    });
    raw.listen(location.path); await once(raw, 'listening');
    try { f.effects.push(['connect', await result(() => f.connect())]); }
    finally { for (const socket of sockets) socket.destroy(); await new Promise(resolve => raw.close(resolve)); }
  });
  await socketCase('fragmented-utf8-frame-at-byte-limit', { leading: 'é', frameBytes: 262144, fragmentAtUtf8Byte: 1 }, async f => {
    const server = await f.serve();
    const raw = createConnection(endpoint.voiceEndpoint(f.agentDir).path); raw.on('error', () => {}); raw.resume();
    try {
      await once(raw, 'connect');
      const encode = session => Buffer.from(`${JSON.stringify({ type: 'command', command: { type: 'focus', session } })}\n`);
      const session = 'é' + 'x'.repeat(262144 - encode('é').length);
      const frame = encode(session); const split = frame.indexOf(0xc3) + 1;
      raw.write(wire.HELLO); raw.write(frame.subarray(0, split)); raw.write(frame.subarray(split));
      await f.wait(() => f.effects.some(effect => effect[0] === 'dispatch'));
      const dispatch = f.effects.find(effect => effect[0] === 'dispatch');
      const { createHash } = await import('node:crypto');
      dispatch[1] = { type: dispatch[1].type, sessionBytes: Buffer.byteLength(dispatch[1].session), sessionUtf16: dispatch[1].session.length, sessionSha256: createHash('sha256').update(dispatch[1].session).digest('hex') };
      f.effects.push(['frame.bytes', frame.length]);
    } finally { raw.destroy(); }
    await f.wait(() => server.clients() === 0);
  });

  for (const mode of ['missing', 'create', 'private', 'readable', 'writable', 'symlink', 'file', 'writable-ancestor', 'sticky-ancestor']) {
    const directory = join(root, `directory-${mode}`, 'voice');
    const parent = resolve(directory, '..');
    if (!['missing', 'create'].includes(mode)) {
      await mkdir(parent, { mode: 0o700 });
      if (mode === 'file') await writeFile(directory, 'keep');
      else if (mode === 'symlink') { await mkdir(join(parent, 'target'), { mode: 0o700 }); await symlink(join(parent, 'target'), directory); }
      else await mkdir(directory, { mode: mode === 'readable' ? 0o750 : mode === 'writable' ? 0o770 : 0o700 });
      if (mode === 'writable-ancestor') await chmod(parent, 0o777);
      if (mode === 'sticky-ancestor') await chmod(parent, 0o1777);
    }
    const observed = await result(() => endpoint.checkVoiceDirectory(directory, mode === 'create'));
    add('directory', mode, { path: directory, create: mode === 'create', mode }, observed);
    await chmod(parent, 0o700).catch(error => { if (error.code !== 'ENOENT') throw error; });
  }
  const { claimUnixListener } = await load('voice/control/ownership.js');
  for (const mode of ['fresh', 'live', 'dead', 'invalid-token', 'multiple-tokens', 'empty', 'nonprivate', 'file', 'symlink']) {
    const directory = join(root, `ownership-${mode}`); await mkdir(directory, { mode: 0o700 });
    const lock = join(directory, 'control.lock');
    if (mode !== 'fresh') {
      if (mode === 'file') await writeFile(lock, 'keep');
      else if (mode === 'symlink') { await mkdir(join(directory, 'target'), { mode: 0o700 }); await symlink(join(directory, 'target'), lock); }
      else {
        await mkdir(lock, { mode: mode === 'nonprivate' ? 0o750 : 0o700 });
        if (mode === 'live') await writeFile(join(lock, `${process.pid}-.launch-test`), '');
        if (mode === 'dead') {
          assert.throws(() => process.kill(2147483647, 0), error => error.code === 'ESRCH');
          await writeFile(join(lock, '2147483647-.launch-test'), '');
        }
        if (mode === 'invalid-token') await writeFile(join(lock, 'invalid'), '');
        if (mode === 'multiple-tokens') { await writeFile(join(lock, '1-.launch-a'), ''); await writeFile(join(lock, '2-.launch-b'), ''); }
      }
    }
    const observed = await result(async () => {
      const release = claimUnixListener(directory);
      const { readdir } = await import('node:fs/promises');
      const tokens = await readdir(lock);
      const value = { claimed: true, directoryMode: (await lstat(lock)).mode & 0o777, tokenCount: tokens.length, tokenMode: (await lstat(join(lock, tokens[0]))).mode & 0o777, tokenNamesCurrentPid: tokens[0].startsWith(`${process.pid}-.launch-`) };
      release(); value.released = endpoint.pathStat(lock) === undefined;
      return value;
    });
    add('ownership', mode, { directory, mode }, observed);
  }

  const { accepted } = await load('acp/daemon-session.js');
  const { clientConfigurationRoot } = await load('client-application.js');
  const { uiText } = await load('client/ui.js');
  const { VOICE_INTERACTION_KINDS } = await load('voice/sessions/index.js');
  const mocks = { accepted, clientConfigurationRoot, uiText, VoiceAlreadyRunningError: control.VoiceAlreadyRunningError, VOICE_INTERACTION_KINDS };
  const mockKey = '__felanVoiceRuntimeRecorder';
  globalThis[mockKey] = mocks;
  const replacements = new Map([
    ['../acp/daemon-session.js', ['accepted', 'createDaemonClient']],
    ['../client-application.js', ['clientConfigurationRoot', 'getClientAgentDir']],
    ['../client/ui.js', ['uiText']],
    ['./audio.js', ['createAudioPeer']], ['./keys.js', ['createVoiceKeys']],
    ['./control/index.js', ['connectVoiceControl', 'serveVoiceControl', 'VoiceAlreadyRunningError']],
    ['./engine/index.js', ['createVoiceEngine']], ['./sessions/index.js', ['createVoiceSessions', 'VOICE_INTERACTION_KINDS']],
    ['./terminal/index.js', ['runVoiceTerminal']],
  ]);
  const mainURL = new URL('voice/main.js', original).href;
  const hooks = registerHooks({ resolve(specifier, context, next) {
    if (context.parentURL === mainURL && replacements.has(specifier)) {
      const source = replacements.get(specifier).map(name => `export const ${name} = (...args) => globalThis.${mockKey}.${name}(...args);`).join('\n')
        .replace(`export const VOICE_INTERACTION_KINDS = (...args) => globalThis.${mockKey}.VOICE_INTERACTION_KINDS(...args);`, `export const VOICE_INTERACTION_KINDS = globalThis.${mockKey}.VOICE_INTERACTION_KINDS;`)
        .replace(`export const VoiceAlreadyRunningError = (...args) => globalThis.${mockKey}.VoiceAlreadyRunningError(...args);`, `export const VoiceAlreadyRunningError = globalThis.${mockKey}.VoiceAlreadyRunningError;`);
      return { url: `data:text/javascript,${encodeURIComponent(source)}`, shortCircuit: true };
    }
    return next(specifier, context);
  } });
  const { runVoice } = await load('voice/main.js');
  const signIn = 'Sign in to OpenAI Codex with /login to use GPT-Live.';
  const mainModel = { ...live, id: 'gpt-live-1.1-codex', voices: ['cove'], defaultVoice: 'cove' };
  const mainScripts = [
    { name: 'unsupported-operation', operations: ['config.get'] },
    { name: 'no-available-model-foreground', config: {}, available: false },
    { name: 'no-available-model-background', config: {}, available: false, options: { background: true } },
    ...['darwin', 'linux', 'win32'].map(platform => ({ name: `first-available-${platform}`, platform, config: {} })),
    { name: 'fallback-keeps-update-timing', config: { updates: 'after-you-speak' } },
    { name: 'isolated-control-target', options: { daemonRuntime: '$ROOT/runtime' } },
    { name: 'owner-focus-before-call', options: { focus: 'work', call: true } },
    { name: 'settings-callbacks', callbacks: true },
    { name: 'remote-focus-before-call', remote: true, options: { focus: 'remote', call: true } },
    { name: 'remote-loss', remote: true, lose: true },
    { name: 'remote-background-does-not-dispatch', remote: true, options: { background: true, focus: 'remote', call: true } },
    { name: 'startup-race', race: true, options: { call: true } },
    { name: 'cleanup-error', closeError: true },
    { name: 'signal-before-connect', connectSignal: true, options: { background: true } },
    ...['SIGINT', 'SIGTERM', 'shutdown'].map(signal => ({ name: `background-${signal}`, signal, options: { background: true } })),
    ...[
      ['transient-call', [['status', { phase: 'connecting', mode: 'call' }], ['status', { phase: 'off', mode: 'idle' }]]],
      ['transient-clients', [['clients', 1], ['clients', 0]]],
      ['transient-errors', [['status', { phase: 'connecting', error: 'First failure' }], ['status', { phase: 'off', error: 'Second failure' }], ['status', { error: '' }], ['status', { error: 'First failure' }], ['status', { error: '' }]]],
    ].map(([name, burst]) => ({ name, idle: true, options: { background: true }, steps: [
      ['advance', 299999], ['burst', burst], ['advance', 1], ['checkpoint', 'old-deadline'],
      ['advance', 299998], ['checkpoint', 'before-reset-expiry'], ['advance', 1],
    ] })),
    { name: 'uninterrupted-idle', idle: true, options: { background: true, focus: 'work', call: true }, steps: [
      ['advance', 299999], ['status', { phase: 'connecting', mode: 'call' }], ['advance', 300000], ['checkpoint', 'active'],
      ['status', { phase: 'off', mode: 'idle', error: 'Call failed' }], ['status', {}], ['advance', 299999],
      ['clients', 1], ['advance', 300000], ['checkpoint', 'attached'], ['clients', 0], ['advance', 299999], ['checkpoint', 'before-idle-expiry'], ['advance', 1],
    ] },
  ];
  try {
    for (const script of mainScripts) {
      setPlatform(script.platform ?? platform);
      const effects = [];
      const source = new EventEmitter();
      const timers = new Map();
      let now = 0;
      let timerId = 0;
      const oldSetTimeout = globalThis.setTimeout;
      const oldClearTimeout = globalThis.clearTimeout;
      globalThis.setTimeout = (fn, ms, ...args) => { const id = ++timerId; timers.set(id, { at: now + ms, fn: () => fn(...args) }); return id; };
      globalThis.clearTimeout = id => timers.delete(id);
      const tick = ms => {
        const until = now + ms;
        for (;;) {
          const next = [...timers].filter(([, timer]) => timer.at <= until).sort((a, b) => a[1].at - b[1].at || a[0] - b[0])[0];
          if (!next) break;
          now = next[1].at; timers.delete(next[0]); next[1].fn();
        }
        now = until;
      };
      const ready = Promise.withResolvers();
      const localListeners = new Set();
      const clientListeners = new Set();
      const lost = new Map();
      let status = initial;
      let clients = 0;
      let savedOptions;
      let servedEngine;
      let config = script.config ?? { model: 'openai-codex/gpt-live-1.1-codex' };
      const catalog = [{ ...mainModel, available: script.available !== false, ...(script.available === false ? { reason: signIn } : {}) }];
      function handle(name) {
        const loss = Promise.withResolvers(); lost.set(name, loss);
        return { build: 'test', lost: loss.promise, status: () => status, dispatch(command) { effects.push([`${name}.dispatch`, command]); }, onStatus(listener) { localListeners.add(listener); return () => localListeners.delete(listener); }, async close() { effects.push([`${name}.close`]); if (name === 'local' && script.closeError) throw new Error('Closing failed'); } };
      }
      const local = handle('local'); const loopback = handle('loopback'); const remote = handle('remote'); const winner = handle('winner');
      const client = {
        capabilities: { operations: script.operations ?? ['host.voice.connect'] },
        async connect() { effects.push(['daemon.connect']); if (script.connectSignal) { source.emit('SIGTERM'); throw new Error('Client closed'); } },
        close() { effects.push(['daemon.close']); },
        async request(operation, params) {
          effects.push(['daemon.request', operation, params]);
          if (operation === 'config.get') return { outcome: 'accepted', result: { values: { voice: config } } };
          if (operation === 'host.voice.models') return { outcome: 'accepted', result: { models: catalog } };
          if (operation === 'config.set') { config = params.values.voice; return { outcome: 'accepted', result: {} }; }
          throw new Error(`Unexpected request: ${operation}`);
        },
      };
      let connects = 0;
      Object.assign(mocks, {
        getClientAgentDir() { throw new Error('Missing isolated agent directory'); },
        async createDaemonClient(target, kind, interactions) { effects.push(['daemon.create', target, kind, interactions]); return client; },
        createAudioPeer() { throw new Error('Real media is forbidden'); }, createVoiceKeys() { throw new Error('Real keys are forbidden'); },
        createVoiceSessions(options) { effects.push(['sessions.create', { dedicatedClient: options.client === client }]); return {}; },
        createVoiceEngine(options) { savedOptions = options; effects.push(['engine.create', { settings: options.settings, loadSettings: typeof options.loadSettings === 'function', saveSettings: typeof options.saveSettings === 'function', voiceModels: typeof options.voiceModels === 'function', backgroundLog: typeof options.log === 'function' }]); return local; },
        async connectVoiceControl(target) {
          effects.push(['control.connect', { ...target, ...(target.timeoutMs === undefined ? {} : { timeoutMs: { positive: target.timeoutMs > 0, atMostStartupTimeout: target.timeoutMs <= 10000 } }) }]);
          connects++;
          return script.remote ? remote : connects === 1 ? undefined : script.race ? winner : loopback;
        },
        async serveVoiceControl(engine, target) {
          effects.push(['control.serve', target]); servedEngine = engine;
          if (script.race) throw new control.VoiceAlreadyRunningError();
          return { clients: () => clients, onClients(listener) { clientListeners.add(listener); ready.resolve(); return () => clientListeners.delete(listener); }, async close() { effects.push(['control.close']); } };
        },
        async runVoiceTerminal(engine, signal, start, target) {
          const name = engine === loopback ? 'loopback' : engine === winner ? 'winner' : 'remote';
          effects.push(['terminal.start', name, target, { aborted: signal.aborted }]);
          if (script.lose) { const aborted = new Promise(resolve => signal.addEventListener('abort', resolve, { once: true })); lost.get(name).resolve(); await aborted; effects.push(['terminal.aborted', signal.aborted]); }
          else {
            start();
            if (script.callbacks) {
              config = { model: 'openai/new-model', key: 'f9', updates: 'after-you-speak' };
              effects.push(['settings.loaded', await savedOptions.loadSettings()]);
              config = { model: 'openai-codex/gpt-live-1.1-codex', voice: 'cove', key: 'f9' };
              await savedOptions.saveSettings({ language: 'bg', updates: 'after-you-speak' });
              effects.push(['models.loaded', await savedOptions.voiceModels()]);
            }
          }
          effects.push(['terminal.end']);
        },
      });
      try {
        const options = Object.fromEntries(Object.entries(script.options ?? {}).map(([key, value]) => [key, typeof value === 'string' ? value.replaceAll('$ROOT', root) : value]));
        const running = runVoice({ agentDir: join(root, 'agent'), ...options, signalSource: source, writeError: line => effects.push(['error', line]) });
        if (script.signal || script.idle) {
          await ready.promise;
          const update = change => { status = { ...status, ...change }; for (const listener of localListeners) listener(status); };
          if (script.signal) {
            update({ phase: 'listening', mode: 'call' });
            if (script.signal === 'shutdown') servedEngine.dispatch({ type: 'shutdown' });
            else source.emit(script.signal);
          } else for (const [type, value] of script.steps) {
            if (type === 'burst') for (const [kind, item] of value) {
              if (kind === 'status') update(item);
              if (kind === 'clients') { clients = item; for (const listener of clientListeners) listener(clients); }
            }
            if (type === 'advance') tick(value);
            if (type === 'status') update(value);
            if (type === 'clients') { clients = value; for (const listener of clientListeners) listener(clients); }
            if (type === 'checkpoint') effects.push(['checkpoint', value, { engineClosed: effects.some(effect => effect[0] === 'local.close'), timers: timers.size }]);
          }
        }
        effects.push(['exit', await running]);
        effects.push(['cleanup', { signals: source.eventNames(), statusListeners: localListeners.size, clientListeners: clientListeners.size, timers: timers.size }]);
        add('main', script.name, { ...script, platform: script.platform ?? platform }, { effects });
      } finally { globalThis.setTimeout = oldSetTimeout; globalThis.clearTimeout = oldClearTimeout; }
    }
  } finally { hooks.deregister(); delete globalThis[mockKey]; setPlatform(platform); }

  const recording = () => `${JSON.stringify({ original: originalCommit, node: process.versions.node, cases }, null, 2)}\n`;
  const originalCommit = (await readFile(new URL('../../../migration/ORIGINAL', import.meta.url), 'utf8')).trim();
  const output = new URL('./cases.json', import.meta.url);
  if (process.argv.includes('--check')) {
    const saved = JSON.parse(await readFile(output, 'utf8'));
    assert.equal(cases.length, saved.cases.length, 'Case count differs');
    for (let index = 0; index < cases.length; index++) assert.deepEqual(cases[index], saved.cases[index], `${cases[index].kind}/${cases[index].name}`);
    assert.equal(recording(), await readFile(output, 'utf8'));
  }
  else await writeFile(output, recording());
  console.log(JSON.stringify({ cases: cases.length, kinds: Object.fromEntries([...new Set(cases.map(value => value.kind))].map(kind => [kind, cases.filter(value => value.kind === kind).length])) }));
} finally {
  setPlatform(platform);
  for (const [key, value] of Object.entries(oldEnvironment)) { if (value === undefined) delete process.env[key]; else process.env[key] = value; }
  await rm(root, { recursive: true, force: true });
}
