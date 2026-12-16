import childProcess from 'node:child_process';
import { syncBuiltinESMExports } from 'node:module';
import { readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { mock } from 'node:test';

const original = new URL('../../../original/', import.meta.url);
const fixture = fileURLToPath(new URL('packages/voice/test/fixtures/helper.mjs', original));
const spawn = childProcess.spawn;
childProcess.spawn = (binary, args, options) => spawn(binary, binary === process.execPath ? [fixture, ...args] : args, options);
syncBuiltinESMExports();
const { startVoiceHelper, startVoiceKeyMonitor } = await import(new URL('packages/voice/dist/index.js', original));
const cases = [];
const call = (name, mode, steps) => cases.push({ name, kind: 'audio', mode, steps });
const keys = (name, mode, steps = []) => cases.push({ name, kind: 'keys', mode, steps });
call('audio-roundtrip', '', [
  ['devices'], ['offer', { microphone: 'm', speaker: 's', inputMuted: true }], ['answer', 'answer'],
  ['mute', true], ['suppress', false], ['send', { type: 'response.create', text: 'привет' }], ['suppress', true], ['stop'],
  ['offer', {}],
]);
call('audio-helper-error-is-recoverable', 'error', [['offer', {}], ['devices']]);
for (const state of ['failed', 'closed']) call(`audio-${state}`, '', [['offer', {}], ['answer', state], ['answer', 'answer']]);
call('audio-process-exit', '', [['offer', {}], ['answer', 'exit'], ['devices']]);
call('audio-version', 'version', []);
for (const mode of ['oversized', 'unknown']) call(`audio-${mode}`, mode, [['devices'], ['offer', {}]]);
call('audio-device-byte-caps', '', [['offer', { microphone: '💡'.repeat(129) }], ['offer', { speaker: '💡'.repeat(129) }], ['offer', { microphone: '💡'.repeat(128) }]]);
call('audio-sdp-byte-cap', '', [['answer', '💡'.repeat(16_385)]]);
call('audio-data-byte-cap', '', [['send', { text: '💡'.repeat(16_385) }], ['send', []], ['devices']]);
call('audio-overlapping-devices', 'stuck', [['overlap'], ['close']]);
call('audio-connected-timeout', '', [['offer', {}], ['answer-timeout']]);
keys('keys-roundtrip', '', [['arm', true], ['arm', false], ['arm', true]]);
for (const mode of ['before-ready', 'version']) keys(`keys-${mode}`, mode);
for (const mode of ['oversized', 'unknown', 'extra', 'bad-key', 'bad-message', 'bad-reason', 'utf8', 'duplicate-ready', 'exit']) keys(`keys-${mode}`, mode, [['arm-failure', true]]);
keys('keys-ready-timeout', 'no-ready', [['ready-timeout']]);
keys('keys-graceful-close', '', []);
keys('keys-stuck-close', 'stuck', [['status']]);
call('audio-missing-executable', 'missing', []);
keys('keys-missing-executable', 'missing');

const normalize = value => {
  if (typeof value === 'string') return value.replace(/^helper pid \d+$/, 'helper pid <pid>');
  if (Array.isArray(value)) return value.map(normalize);
  if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, normalize(v)]));
  return value;
};
function signal(subscribe, predicate) {
  let unsubscribe;
  const promise = new Promise(resolve => {
    unsubscribe = subscribe(value => { if (predicate(value)) { unsubscribe(); resolve(value); } });
  });
  return promise;
}
async function record(input) {
  const events = [], outcomes = [], logs = [];
  let handle;
  const result = async (op, fn) => {
    try { const value = await fn(); outcomes.push({ op, ok: value ?? null }); }
    catch (e) { outcomes.push({ op, error: e.message }); }
  };
  const env = { FELAN_TEST_HELPER_MODE: input.mode, FELAN_VOICE_HELPER: process.execPath };
  Object.assign(process.env, env);
  await result('start', async () => {
    const binaryPath = input.mode === 'missing' ? fileURLToPath(new URL('./missing-helper', import.meta.url)) : process.execPath;
    if (input.kind === 'audio') {
      handle = await startVoiceHelper({ binaryPath, env, onLog: line => logs.push(line) });
      handle.onState(state => events.push({ type: 'state', state }));
      handle.onEvent(message => events.push({ type: 'data', message }));
      handle.onPlayback(active => events.push({ type: 'playback', active }));
    } else {
      if (input.mode === 'no-ready') {
        mock.timers.enable({ apis: ['setTimeout'] });
        const promise = startVoiceKeyMonitor({ binaryPath });
        const settled = promise.catch(e => { throw e; });
        mock.timers.tick(5000);
        handle = await settled;
      } else handle = await startVoiceKeyMonitor({ binaryPath });
      handle.onKey(action => events.push({ type: 'key', action }));
      handle.onStatus(status => events.push({ type: 'status', status }));
    }
  });
  mock.timers.reset();
  if (handle) {
    for (const [op, value] of input.steps) {
      if (op === 'ready-timeout') continue;
      await result(op, async () => {
        switch (op) {
          case 'devices': return handle.listDevices();
          case 'offer': return handle.createOffer(value);
          case 'answer': return handle.applyAnswer(value);
          case 'mute': return handle.setInputMuted(value);
          case 'suppress': return handle.setSpeakerSuppressed(value);
          case 'send': return handle.send(value);
          case 'stop': return handle.stop();
          case 'close': return handle.close();
          case 'arm': {
            const done = signal(fn => handle.onKey(fn), action => action === (value ? 'cancel' : 'up'));
            handle.arm(value); await done; return null;
          }
          case 'arm-failure': {
            const done = signal(fn => handle.onStatus(fn), status => !status.available && status.reason === 'failed');
            handle.arm(value); await done; return null;
          }
          case 'status': {
            const status = handle.status ?? await signal(fn => handle.onStatus(fn), () => true);
            return { ...status, message: '<pid>' };
          }
          case 'overlap': {
            const first = handle.listDevices().catch(e => e.message);
            await result('duplicate-devices', () => handle.listDevices());
            const close = handle.close();
            const firstError = await first;
            await close;
            return firstError;
          }
          case 'answer-timeout': {
            const disconnected = signal(fn => handle.onState(fn), state => state === 'disconnected');
            mock.timers.enable({ apis: ['setTimeout'] });
            const answer = handle.applyAnswer('wait');
            const settled = answer.catch(e => e.message);
            await disconnected;
            mock.timers.tick(15000);
            const message = await settled;
            mock.timers.reset();
            throw new Error(message);
          }
          default: throw new Error(`Unknown operation ${op}`);
        }
      });
    }
    await result('close', () => handle.close());
    await result('close-again', () => handle.close());
  }
  mock.timers.reset();
  if (input.mode === 'stuck') for (let i = events.length - 1; i >= 0; i--) if (events[i].type === 'status') events.splice(i, 1);
  return { ...input, outcomes: normalize(outcomes), events: normalize(events), logs: normalize(logs) };
}
const { parseHelperEvent, parseVoiceKeyEvent } = await import(new URL('packages/voice/dist/protocol.js', original));
const { readLines } = await import(new URL('packages/voice/dist/lines.js', original));
const { Readable } = await import('node:stream');
const protocolCases = [];
for (const keys of [false, true]) {
  const values = [null, [], {}, { type: 'ready', version: 1 }, { type: 'ready', version: -1 }, { type: 'ready', version: 1.5 },
    { type: 'ready', version: 9007199254740991 }, { type: 'ready', version: 9007199254740992 },
    { type: 'ready', version: 1, extra: true }, { type: 'listening' }, { type: 'listening', extra: true },
    { type: 'key', action: 'down' }, { type: 'key', action: 'up' }, { type: 'key', action: 'cancel' }, { type: 'key', action: 'tap' },
    { type: 'unavailable', reason: 'permission', message: 'Allow Accessibility' }, { type: 'unavailable', reason: 'failed', message: false },
    { type: 'unavailable', reason: 'missing', message: 'x' }, { type: 'state', state: 'connected' }, { type: 'state', state: 'other' },
    { type: 'playback', active: true }, { type: 'playback', active: 1 }, { type: 'offer', sdp: 'x' }, { type: 'offer', sdp: 'x'.repeat(65537) },
    { type: 'error', message: 'problem' }, { type: 'stopped' }, { type: 'stopped', extra: null },
    { type: 'data', message: JSON.stringify({ text: 'привет' }) }, { type: 'data', message: 'false' },
    { type: 'data', message: '{}' }, { type: 'data', message: '{' }, { type: 'data', message: ' '.repeat(65537) },
    { type: 'devices', inputs: [{ id: 'm', name: 'Mic', is_default: true }], outputs: [] },
    { type: 'devices', inputs: [{ id: 'm', name: 'Mic', is_default: true, extra: true }], outputs: [] },
    { type: 'devices', inputs: [{ id: '💡'.repeat(129), name: 'Mic', is_default: true }], outputs: [] },
    { type: 'devices', inputs: null, outputs: [] }];
  for (const value of values) {
    const line = JSON.stringify(value);
    try { protocolCases.push({ keys, line, ok: (keys ? parseVoiceKeyEvent : parseHelperEvent)(line) }); }
    catch { protocolCases.push({ keys, line, ok: null }); }
  }
}
const lineCases = [];
for (const chunks of [['abcd\nx\nlast'], ['abc\n\nz'], ['a', 'b', 'c', '\nx', '\ny'], ['abcd', 'e', '\nabc'], ['abc'], [''], ['\r\n', 'x\r']]) {
  const events = [];
  const stream = Readable.from(chunks.map(chunk => Buffer.from(chunk)));
  readLines(stream, 3, line => events.push({ line: [...line] }), () => events.push({ oversized: true }));
  await new Promise(resolve => stream.once('end', resolve));
  lineCases.push({ chunks, limit: 3, events });
}
const recordings = [];
for (const input of cases) {
  recordings.push(await record(input));
  console.error(`Recorded ${input.name}`);
}
const commit = (await readFile(new URL('../../../migration/ORIGINAL', import.meta.url), 'utf8')).trim();
await writeFile(new URL('./recording.json', import.meta.url), `${JSON.stringify({ commit, cases: recordings, protocolCases, lineCases }, null, 2)}\n`);
console.log(`Recorded ${recordings.length} driver cases, ${protocolCases.length} protocol cases, ${lineCases.length} line cases`);
