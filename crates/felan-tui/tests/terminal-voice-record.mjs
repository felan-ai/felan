import assert from 'node:assert/strict';
import { readFile, realpath, writeFile, mkdtemp, rm } from 'node:fs/promises';
import { registerHooks } from 'node:module';
import { pathToFileURL } from 'node:url';

if (process.version !== 'v22.23.4') throw new Error('Node 22.23.4 is required');
const isolated = await mkdtemp('/tmp/felan-terminal-voice-record-');
const previous = { ...process.env };
const platform = process.platform;
const sourceURL = pathToFileURL(await realpath(new URL('../../../original/apps/felan/dist/tui/voice.js', import.meta.url))).href;
const source = await readFile(new URL(sourceURL), 'utf8');
const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL === sourceURL && specifier === '../voice/control/index.js') {
      return { shortCircuit: true, url: 'data:text/javascript,export const connectVoiceControl = () => { throw Error("unexpected real control"); }; export const ensureVoiceEngine = connectVoiceControl;' };
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url === sourceURL) return { shortCircuit: true, format: 'module', source: source + '\nexport { parseVoiceKey, statusSegment };\n' };
    return next(url, context);
  },
});
const cases = [];
try {
  Object.assign(process.env, { HOME: isolated, FELAN_AGENT_DIR: `${isolated}/agent`, TMPDIR: isolated, FELAN_DEPENDENCY_INSTALLS: 'deny' });
  const { TerminalVoice, parseVoiceKey, statusSegment, voiceCompletions } = await import(sourceURL);
  for (const os of ['linux', 'darwin']) {
    Object.defineProperty(process, 'platform', { value: os });
    for (const key of ['', 'f8', ' F9 ', 'right-option', ' Right-Option ', 'ctrl+ctrl+f8', ' Ctrl+X ', 'a', 'shift+a', 'space', 'shift+space', 'enter', 'return', 'escape', 'esc', 'ctrl+m', 'ctrl+[', 'ctrl+f8', 'alt+f12', 'super+f9', 'f13', 'ctrl+shift+f8', 'shift+ctrl+f8', 'ctrl++', 'ctrl+pageup']) {
      cases.push({ kind: 'key', platform: os, input: key, expected: parseVoiceKey(key) ?? null });
    }
  }
  for (const prefix of ['', 's', 'st', 'se', 'stop', 'x']) cases.push({ kind: 'completions', input: prefix, expected: voiceCompletions(prefix) });
  const ready = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [] };
  for (const change of [{}, { phase: 'connecting', mode: 'call' }, { phase: 'listening', mode: 'call' }, { phase: 'listening', mode: 'push-to-talk' }, { phase: 'speaking', mode: 'call' }, { notice: 'Session updates waiting. Start voice to hear them.' }, { notice: 'Right Option needs Accessibility access for your terminal app: System Settings → Privacy & Security → Accessibility.' }, { notice: '' }, { phase: 'speaking', notice: 'Session updates waiting. Start voice to hear them.' }]) {
    const status = { ...ready, ...change };
    cases.push({ kind: 'status', input: status, expected: statusSegment(status) });
  }
  const model = { provider: 'openai-codex', id: 'gpt-live-1.1-codex', label: 'GPT-Live', login: 'Codex · ChatGPT login', billing: 'plan', available: true, voices: ['cove', 'ash'], defaultVoice: 'cove' };
  const modelId = `${model.provider}/${model.id}`;
  const scripts = [
    { name: 'unsupported', argument: 'setup', supported: false },
    { name: 'usage', argument: 'invalid' },
    { name: 'no-call', argument: 'stop' },
    { name: 'stop-call', argument: 'stop', connected: { phase: 'speaking', mode: 'call' } },
    { name: 'start-with-available-model', argument: '' },
    { name: 'start-with-saved-model', argument: '', config: { model: modelId, key: 'f8' } },
    { name: 'no-session', argument: '', session: null },
    { name: 'no-models', argument: 'setup', models: [] },
    { name: 'setup-defaults', argument: 'setup', selections: [modelId, '', '', 'f8', 'immediate'] },
    { name: 'setup-custom-invalid', argument: 'setup', selections: [modelId, '', '', 'custom', 'immediate'], inputs: ['ctrl+ctrl+f8', ' Ctrl+X '] },
    { name: 'setup-next-call', argument: 'setup', connected: { phase: 'listening', mode: 'call' }, selections: [modelId, 'ash', 'bg', 'f8', 'after-you-speak'], confirm: true },
    { name: 'setup-cancel-next-call', argument: 'setup', connected: { phase: 'listening', mode: 'call' }, selections: [modelId, 'ash', 'bg', 'f8', 'after-you-speak'], confirm: false },
    ...[[], [modelId], [modelId, 'ash'], [modelId, 'ash', 'bg'], [modelId, 'ash', 'bg', 'custom'], [modelId, 'ash', 'bg', 'f8']].map((selections, index) => ({ name: `cancel-${index}`, argument: 'setup', selections })),
  ];
  Object.defineProperty(process, 'platform', { value: 'linux' });
  for (const script of scripts) {
    const calls = [];
    const selections = [...script.selections ?? []];
    const inputs = [...script.inputs ?? []];
    let status = { ...ready, ...script.connected };
    const listeners = new Set();
    const lost = Promise.withResolvers();
    const engine = { status: () => status, lost: lost.promise, onStatus(listener) { listeners.add(listener); return () => listeners.delete(listener); }, dispatch(command) { calls.push(['dispatch', command]); }, async close() { calls.push(['close']); } };
    const controller = {
      client: { capabilities: { operations: script.supported === false ? [] : ['host.voice.models'] } },
      sessionId: script.session === null ? undefined : 'session',
      subscribe: () => () => {},
      setNotice: notice => calls.push(['notice', notice]),
      async perform(operation, params) {
        calls.push(['perform', operation, params]);
        return { outcome: 'accepted', result: operation === 'host.voice.models' ? { models: script.models ?? [model] } : operation === 'config.get' ? { values: { voice: script.config ?? {} } } : {} };
      },
    };
    const dialogs = {
      async select(...args) { calls.push(['select', ...args]); return selections.shift(); },
      async input(...args) { calls.push(['input', ...args]); return inputs.shift(); },
      async confirm(...args) { calls.push(['confirm', ...args]); return script.confirm ?? false; },
    };
    const voice = new TerminalVoice(controller, '/fixture', () => calls.push(['render']), {
      async connect(options) { calls.push(['connect', options]); return script.connected ? engine : undefined; },
      async ensure(options) { calls.push(['ensure', options]); return engine; },
    });
    if (calls.length) throw new Error('Voice eagerly connected');
    const accepted = await voice.submit(dialogs, script.argument);
    const statusText = voice.statusText;
    await voice.close();
    cases.push({ kind: 'adapter', name: script.name, input: script, expected: { accepted, statusText, calls } });
  }
  const output = new URL('terminal-voice-cases.json', import.meta.url);
  if (process.argv.includes('--check')) {
    assert.deepEqual(cases, JSON.parse(await readFile(output, 'utf8')));
    console.log(`${cases.length} original terminal voice cases checked`);
  } else {
    await writeFile(output, JSON.stringify(cases, null, 2) + '\n');
    console.log(`${cases.length} original terminal voice cases recorded`);
  }
} finally {
  hooks.deregister();
  Object.defineProperty(process, 'platform', { value: platform });
  for (const key of Object.keys(process.env)) delete process.env[key];
  Object.assign(process.env, previous);
  await rm(isolated, { recursive: true, force: true });
}
