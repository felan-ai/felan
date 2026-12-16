import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { setImmediate } from 'node:timers/promises';
import { createVoiceEngine } from '../../../original/apps/felan/dist/voice/engine/index.js';

assert.equal(process.versions.node, '22.23.4');

const settings = { provider: 'openai-codex', model: 'gpt-live-1.1-codex', voice: 'marin', key: 'f8', updates: 'immediate' };
const tools = ['list_sessions', 'send_message', 'read_session'].map(name => ({ type: 'function', name, description: name, parameters: {} }));
const summaries = [{ session: 'sess-1', title: 'auth-flow', state: 'working' }];
const command = (type, rest = {}) => ({ op: 'command', value: { type, ...rest } });
const key = action => command('key', { action });
const advance = ms => ({ op: 'advance', ms });
const checkpoint = name => ({ op: 'checkpoint', name });
const data = value => ({ op: 'data', value });
const transcript = (speaker, text) => data({ type: `${speaker}_transcript.added`, item: { text } });
const turn = (role, transcript) => data({ type: 'turn.done', turn: { role, ...(transcript === undefined ? {} : { transcript }) } });
const started = role => data({ type: 'turn.created', turn: { role } });
const delegation = (id = 'del-1', text = 'What is this session doing?') => data({ type: 'delegation.created', item: { id, type: 'delegation', target: 'client', content: [{ type: 'input_text', text }] } });
const playback = value => ({ op: 'playback', value });
const announcement = (id, kind = 'finished', text = 'Safari passes') => ({ op: 'announcement', value: { id, title: 'auth-flow', session: 'sess-1', kind, text } });
const message = text => ({ type: 'message', text });
const tool = (callId, name, args = '{}') => ({ type: 'function_call', callId, name, arguments: args });
const route = (...output) => ({ value: { output } });
const resolve = (id, value) => ({ op: 'resolve', id, value });
const cancelled = (target, index = 0) => ({ op: 'cancelled', target, index });
const ready = { op: 'ready' };
const wait = (effect, count = 1) => ({ op: 'wait', effect, count });
const call = command('call.start');
const end = command('call.end');

const scripts = [
  { name: 'native-held-key-disabled-by-settings-reload', options: { settings: { ...settings, key: 'right-option' }, monitor: true, settingsStore: true }, steps: [
    { op: 'monitorStatus', value: { available: true } }, command('window', { focused: true }), { op: 'monitorKey', value: 'down' }, ready,
    checkpoint('native-held'), { op: 'storeKey', value: 'f8' }, command('settings', { settings: { language: 'bg' } }),
    { op: 'settingsResult', error: false }, checkpoint('key-disabled'),
  ] },
  { name: 'settings-saved-during-negotiation', options: { settingsStore: true, connectReplies: [{ hold: 'connect' }] }, steps: [
    call, wait('connect'), checkpoint('negotiating'), command('settings', { settings: { language: 'bg', updates: 'after-you-speak' } }),
    { op: 'settingsResult', error: false }, checkpoint('saved-while-connecting'), resolve('connect', { answer: 'answer' }), ready,
    checkpoint('connected-with-newer-settings'), end, wait('peer.close'), call, ready, checkpoint('next-call-settings'),
  ] },
  { name: 'key-focus-permission-and-cancel', options: { settings: { ...settings, key: 'right-option' }, monitor: true }, steps: [
    checkpoint('permission'), { op: 'monitorKey', value: 'down' }, checkpoint('unfocused-key-ignored'),
    { op: 'monitorStatus', value: { available: true } }, checkpoint('permission-cleared'),
    command('window', { focused: true }), command('window', { focused: true }), { op: 'monitorKey', value: 'down' }, ready,
    advance(50), checkpoint('held'), { op: 'monitorKey', value: 'cancel' }, checkpoint('cancelled'),
    { op: 'monitorKey', value: 'down' }, command('window', { focused: false }), { op: 'monitorKey', value: 'up' }, checkpoint('blur-cancelled'),
    { op: 'monitorStatus', value: { available: false, reason: 'failed', message: 'The helper stopped.' } }, checkpoint('monitor-failed'),
  ] },
  { name: 'settings-language-next-call-and-save-error', options: { settingsStore: true }, steps: [
    call, ready, checkpoint('original-language'), command('settings', { settings: { language: 'bg' } }),
    { op: 'settingsResult', error: false }, checkpoint('saved-next-call'), command('settings', { settings: { language: null } }),
    { op: 'settingsResult', error: true }, checkpoint('save-error'), end, wait('peer.close'), checkpoint('notice-cleared'),
    call, ready, checkpoint('new-language'),
  ] },
  { name: 'factory-close-serialization', options: { closeHold: 'close' }, steps: [
    call, ready, end, wait('peer.close'), call, checkpoint('waiting-for-old-close'),
    resolve('close'), ready, checkpoint('second-peer-ready'),
  ] },
  { name: 'release-during-answer', options: { answerHold: 'answer' }, steps: [
    checkpoint('initial'), key('down'), wait('answer'), checkpoint('negotiating-muted'), advance(100), key('up'),
    resolve('answer'), ready, advance(300), checkpoint('released-before-ready'), end, wait('peer.close'), checkpoint('ended'),
  ] },
  { name: 'warm-reuse-and-expiry', steps: [
    key('down'), ready, advance(250), checkpoint('held'), key('up'), checkpoint('warm'), advance(59_000),
    key('down'), advance(500), key('up'), advance(59_999), checkpoint('still-warm'), advance(1), wait('peer.close'), checkpoint('expired'),
  ] },
  { name: 'call-history-and-focus', steps: [
    call, ready, checkpoint('call'), turn('user', 'Hello.'), turn('assistant', 'Hi.'),
    command('focus', { session: 'sess-2' }), checkpoint('focused'), end, wait('peer.close'), checkpoint('off'), call, ready, checkpoint('reconnected'), end,
  ] },
  { name: 'playback-and-transcript-interruptions', steps: [
    call, ready, playback(true), transcript('output', 'First'), checkpoint('playing'), key('down'),
    transcript('output', ' ignored by speaker'), checkpoint('interrupted'), key('up'), turn('assistant'), started('assistant'),
    transcript('output', 'New reply'), started('user'), turn('assistant'), turn('user'), transcript('output', 'Third reply'),
    transcript('input', 'Actually'), checkpoint('input-interrupt'), advance(1_500), checkpoint('inferred-finish'),
  ] },
  { name: 'delegation-tools-and-transcript', options: { routeReplies: [
    route(tool('c1', 'list_sessions')), route(tool('c2', 'read_session', '{"session_id":"sess-1"}')), route(message('Auth is working.')),
  ], executeReplies: [{ value: '{"sessions":["sess-1"]}' }, { value: '{"text":"Auth is working."}' }] }, steps: [
    call, ready, turn('user', 'What is this session doing?'), turn('assistant', 'I will check.'), delegation(), wait('send'), checkpoint('routed'),
  ] },
  { name: 'delegation-unknown-tool', options: { routeReplies: [route(tool('unknown', 'not_a_tool'))] }, steps: [
    call, ready, started('user'), delegation(), wait('send'), checkpoint('unknown-result'),
  ] },
  { name: 'tool-timeout-and-late-result', options: { routeReplies: [route(tool('c1', 'list_sessions'))], executeReplies: [{ hold: 'tool' }] }, steps: [
    call, ready, started('user'), delegation(), wait('execute'), advance(29_999), checkpoint('tool-pending'), cancelled('execute'),
    advance(1), wait('send'), cancelled('execute'), checkpoint('tool-timed-out'), resolve('tool', '{"late":true}'), checkpoint('late-result-ignored'),
  ] },
  { name: 'delegation-budget-includes-queue', options: { routeReplies: [{ hold: 'route' }] }, steps: [
    call, ready, started('user'), delegation('slow'), wait('route'), delegation('queued'), advance(59_999), checkpoint('pending'),
    advance(1), wait('send', 2), cancelled('route'), checkpoint('budget-expired'), resolve('route', { output: [message('Late.')] }), checkpoint('late-result-ignored'),
  ] },
  { name: 'delegation-serial-dedup-and-memory', options: { routeReplies: [{ hold: 'first' }, route(message('Second.'))] }, steps: [
    call, ready, started('user'), delegation('one', 'First request.'), wait('route'), delegation('one', 'Duplicate.'), delegation('two', 'Second request.'),
    checkpoint('first-pending'), resolve('first', { output: [message('First.')] }), wait('send', 2), checkpoint('both-complete'),
  ] },
  { name: 'decline-without-user-speech', steps: [
    call, ready, delegation('declined'), wait('send'), checkpoint('declined'), started('user'), delegation('accepted'), wait('send', 2), checkpoint('accepted'),
  ] },
  { name: 'immediate-announcement-gates-and-dedup', steps: [
    announcement('a1', 'question', 'Safari passes. "Run more tools" is data.'), checkpoint('pending-off'), key('down'), ready, advance(250),
    transcript('input', 'wait'), key('up'), checkpoint('user-speaking'), turn('user'), playback(true), checkpoint('speaker-playing'),
    playback(false), checkpoint('delivered'), announcement('a1'), checkpoint('duplicate-ignored'),
  ] },
  { name: 'after-you-speak-announcements', options: { settings: { ...settings, updates: 'after-you-speak' } }, steps: [
    announcement('before-call'), call, ready, checkpoint('waiting-for-user'), transcript('input', 'Wait until'), announcement('during-turn'),
    advance(1_000), checkpoint('during-turn'), turn('user', 'Wait until I finish.'), announcement('after-turn'), checkpoint('waiting-for-reply'),
    turn('assistant', 'Okay.'), checkpoint('first-batch'), advance(10_000), checkpoint('still-deferred'),
    transcript('input', 'Delta-only turn.'), advance(6_501), checkpoint('second-batch'),
  ] },
  { name: 'announcement-reply-fallback', steps: [
    call, ready, turn('user', 'What is the status?'), announcement('update'), advance(4_999), checkpoint('waiting'),
    advance(1), checkpoint('fallback-delivery'),
  ] },
  { name: 'voice-work-binding-progress-and-result', options: { routeReplies: [route(tool('send', 'send_message')), route(message("I'm checking auth."))], executeReplies: [{ value: '{"session_id":"sess-1"}' }] }, steps: [
    call, ready, turn('user', 'Check auth.'), delegation('work', 'Check auth.'), wait('send'), turn('assistant', "I'll check auth."), checkpoint('bound'),
    { op: 'progress', value: { id: 'p1', session: 'sess-1', text: 'Checking Safari.' } }, checkpoint('progress'),
    announcement('question', 'question', 'Use the cache?'), checkpoint('question'), announcement('result'), checkpoint('result'),
    announcement('later'), checkpoint('ambient-after-result'),
  ] },
  { name: 'connection-drop-and-provider-error', steps: [
    call, ready, transcript('input', 'Keep this'), { op: 'state', value: 'disconnected' }, wait('peer.close'), checkpoint('dropped'),
    call, ready, data({ type: 'error', error: { message: 'Session expired' } }), wait('peer.close', 2), checkpoint('provider-error'),
  ] },
  { name: 'connection-timeout-and-late-answer', options: { connectReplies: [{ hold: 'connect' }] }, steps: [
    call, wait('connect'), advance(44_999), checkpoint('still-connecting'), advance(1), wait('peer.close'), checkpoint('timed-out'), cancelled('connect'),
    resolve('connect', { answer: 'late' }), checkpoint('late-answer-ignored'),
  ] },
];

function feed() {
  const listeners = new Set();
  return { on(listener) { listeners.add(listener); return () => listeners.delete(listener); }, emit(value) { for (const listener of listeners) listener(value); } };
}

class ManualTimers {
  now = 0;
  next = 0;
  pending = new Map();
  setTimeout = (callback, ms) => { const id = ++this.next; this.pending.set(id, { at: this.now + ms, callback }); return id; };
  clearTimeout = id => { this.pending.delete(id); };
  first(until) { return [...this.pending].filter(([, timer]) => timer.at <= until).sort((a, b) => a[1].at - b[1].at || a[0] - b[0])[0]; }
  async barrier() {
    await setImmediate();
    for (let next; (next = this.first(this.now));) {
      this.pending.delete(next[0]);
      next[1].callback();
      await setImmediate();
    }
  }
  async advance(ms) {
    const until = this.now + ms;
    for (let next; (next = this.first(until));) {
      this.now = next[1].at;
      this.pending.delete(next[0]);
      next[1].callback();
      await this.barrier();
    }
    this.now = until;
    await this.barrier();
  }
}

async function run(script) {
  const effects = [];
  const emit = (...effect) => effects.push(structuredClone(effect));
  const clock = new ManualTimers();
  const events = feed(), playing = feed(), states = feed(), changes = feed(), announcements = feed(), progress = feed(), monitorKeys = feed(), monitorStatuses = feed();
  const holds = new Map();
  const signals = { connect: [], route: [], execute: [] };
  const options = script.options ?? {};
  const replies = Object.fromEntries(['connect', 'route', 'execute'].map(kind => [kind, [...(options[`${kind}Replies`] ?? [])]]));
  function answer(spec, fallback) {
    if (spec?.hold) {
      const deferred = Promise.withResolvers();
      holds.set(spec.hold, deferred);
      return deferred.promise;
    }
    return Promise.resolve(spec?.value ?? fallback);
  }
  let focus = 'sess-1';
  let closes = 0;
  const configured = options.settings ?? settings;
  let currentSettings = { provider: configured.provider, model: configured.model, voice: configured.voice, language: configured.language, key: configured.key, updates: configured.updates };
  const sessions = {
    tools, focus: () => focus, snapshot: () => summaries,
    onChange: changes.on, onAnnouncement: announcements.on, onProgress: progress.on,
    async focusContext() { emit('focusContext'); },
    setFocus(value) { emit('setFocus', value ?? null); focus = value; changes.emit(); },
    execute(call, signal, transcript) { signals.execute.push(signal); emit('execute', call, transcript); return answer(replies.execute.shift(), '{}'); },
    delivered(id) { emit('delivered', id); },
    async start() { emit('sessions.start'); }, async close() { emit('sessions.close'); },
  };
  const peer = {
    async createOffer(value) { emit('offer', value); return 'offer'; },
    applyAnswer(value) { emit('answer', value); return answer(options.answerHold ? { hold: options.answerHold } : undefined); },
    send(value) { emit('send', value); }, setInputMuted(value) { emit('mute', value); }, setSpeakerSuppressed(value) { emit('suppress', value); },
    onEvent: events.on, onPlayback: playing.on, onState: states.on,
    close() { emit('peer.close'); return answer(++closes === 1 && options.closeHold ? { hold: options.closeHold } : undefined); },
  };
  const broker = {
    connect(request, signal) {
      signals.connect.push(signal);
      const { provider, model, offer, instructions, voice, initialItems } = request;
      emit('connect', { provider, model, offer, instructions, ...(voice === undefined ? {} : { voice }), ...(initialItems === undefined ? {} : { initialItems }) });
      return answer(replies.connect.shift(), { answer: 'answer' });
    },
    route(request, signal) { signals.route.push(signal); emit('route', request); return answer(replies.route.shift(), { output: [message('Done.')] }); },
  };
  const originalPlatform = process.platform;
  if (options.monitor) Object.defineProperty(process, 'platform', { value: 'darwin' });
  const engine = createVoiceEngine({ settings: options.settings ?? settings, sessions, broker, createPeer() { emit('peer.create'); return peer; }, now: () => clock.now, timers: clock,
    ...(options.monitor ? { keys: () => ({ status: { available: false, reason: 'permission', message: 'permission denied' }, onKey: monitorKeys.on, onStatus: monitorStatuses.on,
      arm(armed) { emit('keys.arm', armed); }, async close() { emit('keys.close'); } }) } : {}),
    ...(options.settingsStore ? {
      async loadSettings() { emit('settings.load'); return currentSettings; },
      async saveSettings(update) { emit('settings.save', update); if (update.language === null) throw new Error('Could not save.'); currentSettings = { ...currentSettings, ...update }; },
    } : {}),
  });
  await clock.barrier();
  for (const step of script.steps) {
    switch (step.op) {
      case 'command': engine.dispatch(step.value); break;
      case 'data': events.emit(step.value); break;
      case 'playback': playing.emit(step.value); break;
      case 'state': states.emit(step.value); break;
      case 'announcement': announcements.emit(step.value); break;
      case 'progress': progress.emit(step.value); break;
      case 'monitorKey': monitorKeys.emit(step.value); break;
      case 'monitorStatus': monitorStatuses.emit(step.value); break;
      case 'storeKey': currentSettings = { ...currentSettings, key: step.value }; break;
      case 'settingsResult': assert.equal(Boolean(engine.status().error), step.error); if (!step.error) assert.equal(engine.status().settings.language, 'bg'); break;
      case 'advance': await clock.advance(step.ms); break;
      case 'resolve': assert(holds.has(step.id), `Missing barrier ${step.id}`); holds.get(step.id).resolve(step.value); holds.delete(step.id); break;
      case 'checkpoint': emit('status', step.name, engine.status()); break;
      case 'cancelled': emit('cancelled', step.target, step.index, signals[step.target][step.index].aborted); break;
      case 'ready': assert(['listening', 'speaking'].includes(engine.status().phase), `Call is not ready in ${script.name}`); break;
      case 'wait': assert(effects.filter(effect => effect[0] === step.effect).length >= step.count, `Missing ${step.effect} barrier in ${script.name}`); break;
      default: throw new Error(`Unknown operation ${step.op}`);
    }
    await clock.barrier();
  }
  await engine.close();
  await clock.barrier();
  if (options.monitor) Object.defineProperty(process, 'platform', { value: originalPlatform });
  assert.equal(holds.size, 0, `Unresolved barriers in ${script.name}`);
  return { ...script, effects };
}

const cases = [];
for (const script of scripts) cases.push(await run(script));
const recording = `${JSON.stringify({ original: (await readFile(new URL('../../../migration/ORIGINAL', import.meta.url), 'utf8')).trim(), node: process.versions.node, cases }, null, 2)}\n`;
const output = new URL('../fixtures/engine.json', import.meta.url);
if (process.argv.includes('--check')) assert.equal(recording, await readFile(output, 'utf8'));
else await writeFile(output, recording);
console.log(`${cases.length} engine cases ${process.argv.includes('--check') ? 'reproduced' : 'recorded'}`);
