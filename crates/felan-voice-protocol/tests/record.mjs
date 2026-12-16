import { EventEmitter } from 'node:events';
import { writeFile } from 'node:fs/promises';
import * as p from '../../../original/apps/felan/dist/voice/control/protocol.js';
import * as c from '../../../original/apps/felan/dist/voice/contracts.js';

if (process.versions.node.split('.')[0] !== '22') throw new Error('Record with Node 22.');
const cases = [];
const capture = fn => { try { return { ok: fn() ?? null }; } catch (error) { return { error: error.message }; } };
const summarize = text => {
  const bytes = Buffer.from(text);
  let hash = 14695981039346656037n;
  for (const byte of bytes) hash = BigInt.asUintN(64, (hash ^ BigInt(byte)) * 1099511628211n);
  return { bytes: bytes.length, hash: hash.toString(16).padStart(16, '0') };
};
const run = (op, name, input, fn) => cases.push({ op, name, input, expected: capture(fn) });
const initial = { phase: 'off', mode: 'idle', micMuted: true, sessions: [], captions: [] };
const settings = { provider: 'openai-codex', model: 'gpt-live', key: 'f8', voice: 'alloy', updates: 'after-you-speak' };
const update = { phase: 'speaking', mode: 'call', micMuted: false, focus: 'one', notice: 'ready', settings,
  sessions: [{ session: 'one', title: 'Session', state: 'working', detail: 'Details' }],
  captions: [{ id: 'one', text: 'Hi 👋\nHello', speaker: 'felan', final: true }] };
const choices = { models: [{ model: 'openai-codex/gpt-live', label: 'GPT-Live', available: true, voices: ['alloy'], defaultVoice: 'alloy' }], languages: [{ id: 'bg', label: 'Bulgarian' }] };
const mutations = [null, false, 0, '', [], {}, 'bad'];
const hello = value => run('hello', `hello-${cases.length}`, value, () => p.readHello(value));
for (const v of mutations) hello(v);
for (const v of [{ type: 'hello', protocol: 1 }, { type: 'hello', protocol: 1.0 }, { type: 'hello', protocol: 2 }, { type: 'hello', protocol: '1' }, { type: 'hello', protocol: 1, extra: true }]) hello(v);
for (const build of [...mutations, 'build-window', 'x'.repeat(256), 'x'.repeat(257), '😀'.repeat(128), '😀'.repeat(129)]) hello({ type: 'hello', protocol: 1, build });
const commands = [
 ...['down', 'up', 'tap', 'cancel'].map(action => ({ type: 'key', action })),
 { type: 'window', focused: true }, { type: 'window', focused: false }, { type: 'call.start' }, { type: 'call.end' }, { type: 'focus', session: 'one' }, { type: 'focus' },
 { type: 'settings', settings: { model: 'openai-codex/gpt-live', voice: null, language: 'bg', updates: 'immediate' } },
 { type: 'settings', settings: { language: null } }, { type: 'settings', settings: { voice: '' } }, { type: 'shutdown' },
];
const command = value => {
 run('command', `command-${cases.length}`, { type: 'command', command: value }, () => p.readCommand({ type: 'command', command: value }));
 run('commandWriter', `command-writer-${cases.length}`, value, () => summarize(p.commandFrame(value)));
};
for (const v of commands) { command(v); command({ ...v, extra: true }); for (const key of Object.keys(v).filter(k => k !== 'type')) for (const m of mutations) command({ ...v, [key]: m }); }
for (const v of mutations) command(v);
for (const v of [{}, { language: 'xx' }, { voice: 3 }, { updates: 'later' }, { key: 'f8' }, { model: null }, { updates: null }, { voice: null }, { language: 'en' }]) command({ type: 'settings', settings: v });
for (const value of [{ type: 'command' }, { type: 'command', command: commands[0], extra: true }, { type: 'wrong', command: commands[0] }]) run('command', `command-envelope-${cases.length}`, value, () => p.readCommand(value));
const status = value => {
 run('status', `status-${cases.length}`, { type: 'status', status: value }, () => p.readStatus({ type: 'status', status: value }));
 run('statusWriter', `status-writer-${cases.length}`, value, () => summarize(p.statusFrame(value)));
};
status(initial); status(update); status({ ...update, settings: { ...settings, language: 'bg' }, choices });
const { updates, ...oldSettings } = settings;
status({ ...update, settings: oldSettings });
for (const v of mutations) status(v);
for (const key of Object.keys({ ...update, error: 'e', choices })) for (const v of mutations) status({ ...update, choices, [key]: v });
for (const phase of ['off', 'connecting', 'listening', 'speaking']) for (const mode of ['idle', 'push-to-talk', 'call']) status({ ...initial, phase, mode });
for (const key of Object.keys(settings).concat('language')) for (const v of mutations.concat('later', 'bg')) status({ ...update, settings: { ...settings, [key]: v } });
for (const state of ['idle', 'working', 'waiting', 'bad', null]) status({ ...initial, sessions: [{ session: 's', title: 't', state }] });
for (const speaker of ['user', 'felan', 'action', 'bad', null]) status({ ...initial, captions: [{ id: 'i', text: 't', final: false, speaker }] });
for (const path of ['status', 'settings', 'choices', 'model', 'language', 'session', 'caption']) {
 const v = structuredClone({ ...update, choices });
 const target = { status: v, settings: v.settings, choices: v.choices, model: v.choices.models[0], language: v.choices.languages[0], session: v.sessions[0], caption: v.captions[0] }[path];
 target.extra = true; status(v);
}
for (const value of [{ type: 'status' }, { type: 'status', status: initial, extra: true }, { type: 'wrong', status: initial }]) run('status', `status-envelope-${cases.length}`, value, () => p.readStatus(value));
for (const build of ['', 'a', 'build-window', '-window', 'window', 'abc-window-x', null]) run('supportsWindow', `window-${cases.length}`, build, () => p.supportsWindowCommands(build ?? undefined));
for (const build of ['', 'build-window', '😀'.repeat(256)]) run('engineHello', `engine-hello-${cases.length}`, build, () => summarize(p.engineHello(build)));
run('helloWriter', 'hello-writer', null, () => summarize(p.HELLO));
const expand = spec => spec.bytes ? Buffer.from(spec.bytes) : Buffer.from(spec.prefix ?? '') .toString() + (spec.repeat ?? '').repeat(spec.count ?? 0) + (spec.suffix ?? '');
class FakeSocket extends EventEmitter {
 destroyed = false; writableLength = 0; writes = []; error;
 destroy(error) { this.destroyed = true; this.error = error?.message; }
 write(frame) { this.writes.push(summarize(frame)); }
}
const receive = chunks => {
 const socket = new FakeSocket(); const frames = [];
 p.receiveVoiceFrames(socket, value => frames.push(summarize(JSON.stringify(value))));
 for (const spec of chunks) socket.emit('data', Buffer.from(expand(spec)));
 return { frames, destroyed: socket.destroyed, error: socket.error ?? null };
};
const streams = [
 [{ prefix: '{"x":"😀"}\nnull\n42\ntrue\n[]\n' }],
 [{ prefix: '{"a":' }, { prefix: '1}\n' }],
 [{ bytes: [34, 240, 159] }, { bytes: [152, 128, 34, 10] }],
 [{ prefix: '1\r\n2\n' }], [{ prefix: '' }], [{ prefix: '1' }], [{ prefix: '\n' }], [{ prefix: 'no\n' }],
 [{ bytes: [0xff, 10] }], [{ bytes: [0xef, 0xbb, 0xbf, 49, 10] }], [{ prefix: '1\nno\n2\n' }],
 [{ prefix: '"', repeat: 'a', count: 262141, suffix: '"\n' }],
 [{ prefix: '"', repeat: 'a', count: 262142, suffix: '"\n' }],
 [{ repeat: 'a', count: 262143 }], [{ repeat: 'a', count: 262144 }],
 [{ repeat: 'a', count: 131072 }, { repeat: 'b', count: 131072 }],
 [{ prefix: '"', repeat: 'é', count: 131070, suffix: '"\n' }],
 [{ prefix: '"', repeat: 'é', count: 131071, suffix: '"\n' }],
];
for (const chunks of streams) run('receive', `receive-${cases.length}`, chunks, () => receive(chunks));
for (const destroyed of [false, true]) for (const queued of [0, 524287, 524288, 524289]) for (const size of [0, 1, 2]) {
 const input = { destroyed, queued, size };
 run('send', `send-${cases.length}`, input, () => { const socket = new FakeSocket(); socket.destroyed = destroyed; socket.writableLength = queued; p.sendVoiceFrame(socket, Buffer.alloc(size, 97)); return { destroyed: socket.destroyed, writes: socket.writes }; });
}
for (const count of [262000, 262083, 262084, 262085, 262086, 262087, 262088, 262089, 262090, 262100, 262143, 262144]) {
 const value = { type: 'focus', session: 'a'.repeat(count) };
 run('largeWriter', `large-writer-${count}`, { count }, () => summarize(p.commandFrame(value)));
}
const originalPlatform = process.platform;
for (const platform of ['darwin', 'linux', 'win32']) {
 Object.defineProperty(process, 'platform', { value: platform });
 for (const key of [null, '', 'right-option', 'f8', 'a', 'ß']) run('key', `key-${platform}-${String(key)}`, { platform, key }, () => ({ default: c.defaultVoiceKey(), configured: c.configuredVoiceKey(key ?? undefined), label: c.voiceKeyLabel(key ?? '') }));
 for (const model of [null, '', '/', '/a', 'a/', 'a/b', 'a/b/c', ' a / b ']) {
  const config = model === null ? {} : { model };
  run('config', `config-${platform}-${String(model)}`, { platform, config }, () => c.voiceSettingsFromConfig(config));
 }
 for (const config of [{ model: 'p/m', key: 'right-option', voice: '', language: 'bg', updates: 'after-you-speak' }, { model: 'p/m', voice: 'alloy' }]) run('config', `config-${cases.length}`, { platform, config }, () => c.voiceSettingsFromConfig(config));
}
Object.defineProperty(process, 'platform', { value: originalPlatform });
const jsonGaps = [
 { name: 'lone-surrogate', chunks: [{ prefix: '"\\ud800"\n' }] },
 { name: 'overflow-number', chunks: [{ prefix: '1e400\n' }] },
 { name: 'deep-json', chunks: [{ prefix: '['.repeat(130) + '0' + ']'.repeat(130) + '\n' }] },
].map(({ name, chunks }) => ({ name, input: chunks, expected: receive(chunks) }));
await writeFile(new URL('json-gaps.json', import.meta.url), `${JSON.stringify(jsonGaps, null, 2)}\n`);
await writeFile(new URL('cases.json', import.meta.url), `${JSON.stringify(cases, null, 2)}\n`);
console.log(`Recorded ${cases.length} replay cases and ${jsonGaps.length} known JSON representation gaps.`);
