import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { setImmediate } from 'node:timers/promises';
import { voiceChoices } from '../../../original/apps/felan/dist/voice/settings.js';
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
const batch = (...steps) => ({ op: 'batch', steps });

const scripts = [
  { name: 'append-failure-reconnect-retry', originalOnly: 'AudioPeer.send is infallible in the injected Rust protocol.', options: { sendFailures: 1 }, steps: [call, ready, announcement('updates', 'finished', '🧪'.repeat(160)), wait('peer.close'), checkpoint('append-failed'), call, ready, checkpoint('retried-once')] },
  { name: 'native-chords-cancel-and-blur', options: { settings: { ...settings, key: 'right-option' }, monitor: true }, steps: [{ op: 'monitorStatus', value: { available: true } }, command('window', { focused: true }), { op: 'monitorKey', value: 'down' }, ready, advance(50), { op: 'monitorKey', value: 'up' }, ...Array.from({ length: 2 }, () => [advance(50), { op: 'monitorKey', value: 'down' }, { op: 'monitorKey', value: 'cancel' }]).flat(), advance(400), checkpoint('no-call-or-hint'), batch({ op: 'monitorKey', value: 'down' }, command('window', { focused: false }), { op: 'monitorKey', value: 'up' }), checkpoint('blur-cancelled')] },
  { name: 'event-queue-burst', steps: [batch(...Array.from({ length: 1024 }, (_, i) => command('focus', { session: `sess-${i}` }))), checkpoint('last-focus')] },
  { name: 'settings-queue-burst', options: { settingsStore: true }, steps: [batch(...Array.from({ length: 40 }, () => command('settings', { settings: { language: 'bg' } }))), { op: 'settingsResult', error: false }, checkpoint('all-saves-finished')] },
  { name: 'held-media-factory-release', options: { createHold: 'create' }, steps: [key('down'), wait('peer.create'), advance(100), key('up'), checkpoint('factory-pending'), resolve('create'), ready, advance(300), checkpoint('released-muted')] },
  { name: 'held-media-factory-ended', options: { createHold: 'create' }, steps: [call, wait('peer.create'), end, checkpoint('ended-before-created'), resolve('create'), wait('peer.close'), checkpoint('late-peer-closed')] },
  { name: 'settings-missing-model', options: { settingsStore: true, loadReplies: [{ value: null }] }, steps: [call, checkpoint('no-model')] },
  { name: 'settings-load-error', options: { settingsStore: true, loadReplies: [{ reject: 'Could not read voice settings' }] }, steps: [call, checkpoint('load-failed')] },
  { name: 'settings-held-release', options: { settingsStore: true, loadReplies: [{ hold: 'load' }] }, steps: [key('down'), wait('settings.load'), advance(100), key('up'), advance(300), checkpoint('loading-muted'), resolve('load', { ...settings, key: 'f9' }), ready, checkpoint('new-key-hint')] },
  { name: 'settings-stale-load', options: { settingsStore: true, loadReplies: [{ hold: 'load' }, { value: { ...settings, key: 'f9' } }] }, steps: [call, wait('settings.load'), end, call, ready, resolve('load', settings), checkpoint('stale-ignored')] },
  { name: 'settings-choices-refresh', options: { settingsStore: true, choices: true }, steps: [checkpoint('initial-choices'), call, ready, command('settings', { settings: { language: 'bg' } }), { op: 'settingsResult', error: false }, checkpoint('refreshed-choices')] },
  { name: 'monitor-disable-enable', options: { settings: { ...settings, key: 'right-option' }, monitor: true, settingsStore: true }, steps: [command('window', { focused: true }), { op: 'storeKey', value: 'f8' }, call, ready, checkpoint('disabled'), end, wait('peer.close'), { op: 'storeKey', value: 'right-option' }, command('settings', { settings: { language: 'bg' } }), { op: 'settingsResult', error: false }, checkpoint('reenabled-off'), call, ready, { op: 'monitorKey', value: 'down' }, checkpoint('enabled-again')] },
  { name: 'broker-connect-error', options: { connectReplies: [{ reject: 'Voice model is unavailable' }] }, steps: [call, wait('peer.close'), checkpoint('connect-error')] },
  { name: 'setup-cancel-late-answer', options: { connectReplies: [{ hold: 'connect' }] }, steps: [call, wait('connect'), end, cancelled('connect'), resolve('connect', { answer: 'late' }), wait('peer.close'), checkpoint('cancelled')] },
  ...['tap', 'press'].map(mode => ({ name: `double-${mode}-call-toggle`, steps: [
    ...(mode === 'tap' ? [key('tap'), advance(80), key('tap')] : [key('down'), advance(80), key('up'), advance(80), key('down'), advance(80), key('up')]), ready, advance(61000), checkpoint('latched'),
    ...(mode === 'tap' ? [key('tap'), advance(80), key('tap')] : [key('down'), advance(80), key('up'), advance(80), key('down'), advance(80), key('up')]), wait('peer.close'), checkpoint('unlatched')] })),
  { name: 'focus-context-offer-pending', options: { offerHold: 'offer', focusReply: { value: { session: 'sess-1', title: 'auth-flow', ask: 'Fix Safari', answer: 'The test now passes.' } } }, steps: [call, wait('offer'), checkpoint('offer-pending'), resolve('offer', 'offer'), ready, checkpoint('context-connected')] },
  { name: 'focus-context-error', options: { focusReply: { reject: 'Unavailable' } }, steps: [call, ready, checkpoint('without-context')] },
  { name: 'focus-context-timeout', options: { focusReply: { hold: 'focus' } }, steps: [call, wait('offer'), advance(5000), ready, checkpoint('without-context'), resolve('focus')] },
  { name: 'session-start-timeout-retains-context', options: { startHold: 'start', focusReply: { value: { session: 'sess-1', title: 'auth-flow', answer: 'Tests pass.' } } }, steps: [call, wait('offer'), advance(5000), ready, checkpoint('available-context'), resolve('start')] },
  { name: 'session-first-sample', options: { startHold: 'start', emptySnapshot: true }, steps: [call, wait('offer'), { op: 'snapshot', value: [{ session: 'sess-9', title: 'billing-fix', state: 'working' }] }, resolve('start'), ready, checkpoint('sampled')] },
  { name: 'status-batch-and-caption-bound', steps: [call, ready, batch(transcript('input', 'Hello'), transcript('input', ' Felan'), turn('user'), transcript('output', 'Hi'), transcript('output', '!'), turn('assistant')), checkpoint('coalesced'), batch(...Array.from({ length: 45 }, (_, i) => turn('user', `Turn ${i}`))), checkpoint('bounded')] },
  { name: 'caption-folding-reconnect', options: { routeReplies: [route(tool('c1', 'list_sessions')), route(message('Done.'))] }, steps: [call, ready, started('user'), transcript('output', 'Checking'), delegation(), wait('send'), started('assistant'), transcript('output', ' now.'), turn('assistant', 'Checking now.'), checkpoint('action-between-folded'), transcript('input', 'Earlier'), turn('user', 'Earlier question'), transcript('output', 'Earlier reply'), advance(1501), end, wait('peer.close'), { op: 'snapshot', value: [{ ...summaries[0], title: 'renamed', state: 'idle' }] }, call, ready, turn('user', 'Current transcript'), delegation('current', 'Follow up'), wait('send', 2), checkpoint('history-routed')] },
  { name: 'caption-pause-whitespace-fold', steps: [call, ready, transcript('output', '  It  works'), advance(1500), transcript('output', ' now. '), checkpoint('split'), turn('assistant', 'It works now.'), end, wait('peer.close'), call, ready, checkpoint('folded-history')] },
  { name: 'caption-final-ids-and-boundaries', steps: [call, ready, batch(data({ type: 'turn.done', turn: { role: 'user', id: 'turn', transcript: 'Hello.' } }), data({ type: 'turn.done', turn: { role: 'user', id: 'turn', transcript: 'Hello.' } }), data({ type: 'turn.done', turn: { role: 'user', id: 'next-turn', transcript: 'Hello.' } })), data({ type: 'input_transcript.added', item: { turn_id: 'a', text: 'Cool' } }), data({ type: 'turn.done', turn: { role: 'user', id: 'b', transcript: 'Cool stuff.' } }), transcript('output', 'Wait'), turn('assistant', 'Something else'), transcript('output', 'On it'), turn('assistant'), transcript('output', 'On it'), turn('user', 'Thanks'), transcript('output', ' again'), turn('assistant', 'On it again.'), end, wait('peer.close'), call, ready, checkpoint('final-history')] },
  { name: 'caption-unmatched-interrupted', steps: [call, ready, transcript('output', 'Wait'), started('assistant'), transcript('output', 'Something'), turn('assistant', 'Something else'), checkpoint('unmatched')] },
  { name: 'delegation-before-transcript', steps: [key('down'), ready, advance(300), delegation('held', 'List my sessions'), wait('send'), checkpoint('routed-held')] },
  { name: 'delegation-no-focus', steps: [command('focus'), call, ready, started('user'), delegation(), wait('send'), checkpoint('no-focus')] },
  { name: 'delegation-unicode-chunks', options: { routeReplies: [route(message('a'.repeat(499) + '🧪' + 'é'.repeat(2000)))] }, steps: [call, ready, started('user'), delegation('unicode', 'A'.repeat(4095) + '🧪chars beyond the limit'), wait('send'), checkpoint('unicode')] },
  { name: 'delegation-router-failure', options: { routeReplies: [{ reject: 'No Codex model is available for the voice router' }] }, steps: [call, ready, started('user'), delegation(), wait('send'), checkpoint('safe-failure')] },
  { name: 'delegation-six-steps', options: { routeReplies: Array.from({ length: 6 }, (_, i) => route(tool(`c${i}`, 'list_sessions'))) }, steps: [call, ready, started('user'), delegation(), wait('send'), checkpoint('step-limit')] },
  { name: 'warm-delegation-timeout', options: { routeReplies: [{ hold: 'route' }] }, steps: [key('down'), ready, advance(300), transcript('input', 'Read my session'), key('up'), advance(1000), delegation(), wait('route'), advance(59000), checkpoint('warm-pending'), advance(1000), wait('send'), checkpoint('timeout-spoken'), resolve('route', { output: [] }), advance(60000), wait('peer.close')] },
  { name: 'delegation-four-exchanges', steps: [call, ready, started('user'), batch(...Array.from({ length: 7 }, (_, i) => delegation(`d${i}`, `Request ${i}`))), wait('send', 7), checkpoint('last-four')] },
  { name: 'delegation-obsolete-events', steps: [call, ready, batch(data({ type: 'delegation.created', item: { id: 'bad', type: 'delegation', target: 'responses', content: [] } }), delegation('blank', '   '), data({ type: 'response.event', event: { type: 'response.done' } })), checkpoint('ignored')] },
  { name: 'delegation-cancel-queue', options: { routeReplies: [{ hold: 'route' }] }, steps: [call, ready, started('user'), delegation('in-flight'), wait('route'), delegation('queued'), end, cancelled('route'), wait('peer.close'), call, ready, resolve('route', { output: [tool('late', 'list_sessions')] }), checkpoint('queue-dropped')] },
  { name: 'drop-tool-retains-memory', options: { routeReplies: [route(message('Earlier reply.')), route(tool('c1', 'list_sessions'))], executeReplies: [{ hold: 'tool' }] }, steps: [call, ready, turn('user', 'Earlier transcript'), delegation('earlier', 'Earlier request'), wait('send'), delegation(), wait('execute'), { op: 'state', value: 'failed' }, cancelled('execute'), wait('peer.close'), call, ready, resolve('tool', '{}'), started('user'), delegation('del-1', 'New request'), wait('send', 2), checkpoint('retained')] },
  { name: 'decline-after-update', steps: [call, ready, delegation('before-speech', 'Private text from startup context'), wait('send'), turn('user', 'Thanks'), turn('assistant', 'You are welcome.'), announcement('update'), delegation('after-update', 'Private text from the update'), wait('send', 3), transcript('input', 'List my sessions'), delegation('after-update', 'Replay the declined request'), delegation('real', 'List my sessions'), wait('send', 4), checkpoint('real-request')] },
  ...['user', 'assistant'].map(role => ({ name: `bounded-update-after-${role}`, steps: [call, ready, started(role), announcement('question', 'finished', '🧪'.repeat(160)), advance(2000), checkpoint('waiting'), turn(role), ...(role === 'user' ? [turn('assistant', 'Okay.')] : []), checkpoint('delivered')] })),
  { name: 'announcement-silent-gap', steps: [call, ready, turn('user', 'What is the status?'), announcement('update'), advance(1000), started('assistant'), advance(5000), checkpoint('reply-speaking'), turn('assistant', 'Still working.'), checkpoint('delivered')] },
  { name: 'announcement-pending-router', options: { routeReplies: [{ hold: 'route' }] }, steps: [call, ready, turn('user', 'Check my session.'), delegation(), wait('route'), announcement('update'), advance(5100), checkpoint('waiting-router'), resolve('route', { output: [message('Done.')] }), wait('send', 2), checkpoint('delivered')] },
  { name: 'late-final-does-not-release-update', options: { settings: { ...settings, updates: 'after-you-speak' } }, steps: [call, ready, transcript('input', 'Hello'), advance(1501), announcement('update'), turn('user', 'Hello there.'), turn('assistant', 'Hi.'), checkpoint('still-deferred'), turn('user', 'Another turn.'), turn('assistant', 'Okay.'), checkpoint('delivered')] },
  { name: 'settings-full-reload-next-connect', options: { settingsStore: true }, steps: [call, ready, { op: 'storeSettings', value: { ...settings, provider: 'openai', model: 'gpt-live', voice: 'alloy', key: 'f9' } }, call, checkpoint('unchanged-active'), end, wait('peer.close'), key('down'), ready, transcript('input', 'Read my session'), delegation(), wait('send'), checkpoint('new-provider')] },
  { name: 'after-you-speak-settings-reload', options: { settingsStore: true }, steps: [call, ready, turn('user', 'Earlier turn.'), end, wait('peer.close'), { op: 'storeSettings', value: { ...settings, updates: 'after-you-speak' } }, announcement('before-call'), call, ready, transcript('input', 'Wait until'), announcement('during-turn'), advance(1000), turn('user', 'Wait until I finish.'), announcement('after-turn'), checkpoint('waiting'), turn('assistant', 'Okay.'), checkpoint('first-batch'), advance(10000), transcript('input', 'Delta-only turn.'), advance(6501), checkpoint('second-batch')] },
  { name: 'top-level-provider-error', steps: [call, ready, data({ type: 'error', message: 'Session expired' }), wait('peer.close'), checkpoint('error')] },
  { name: 'read-question-caption', options: { extraTools: ['read_question'], routeReplies: [route(tool('q', 'read_question'))] }, steps: [call, ready, started('user'), delegation(), wait('send'), checkpoint('question-action')] },
  { name: 'caption-delta-before-created', steps: [call, ready, transcript('output', 'Okay,'), started('assistant'), transcript('output', " I've asked it."), turn('assistant', "Okay, I've asked it."), checkpoint('folded')] },
  ...['send_message', 'create_session', 'answer_question'].map(name => ({ name: `work-commentary-${name}`, options: { extraTools: ['create_session', 'answer_question'], routeReplies: [route(tool('start', name)), route(message("I'm checking auth."))], executeReplies: [{ value: '{"session_id":"sess-1"}' }] }, steps: [call, ready, turn('user', 'Check auth.'), delegation('work', 'Check auth.'), wait('send'), turn('assistant', "I'll check auth."), checkpoint('bound')] })),
  ...['{}', '{"session_id":42}', '{"session_id":"sess-1","error":"failed"}', 'not JSON'].map((output, i) => ({ name: `work-unbound-result-${i}`, options: { routeReplies: [route(tool('send', 'send_message'))], executeReplies: [{ value: output }] }, steps: [call, ready, started('user'), delegation(), wait('send'), checkpoint('unbound')] })),
  ...['finished', 'failed', 'question'].map(kind => ({ name: `ambient-update-${kind}`, steps: [announcement('ambient', kind), checkpoint('pending'), call, ready, checkpoint('delivered')] })),
  { name: 'tool-last-six-lines', options: { routeReplies: [route(tool('send', 'send_message'))] }, steps: [call, ready, batch(...Array.from({ length: 8 }, (_, i) => turn(i % 2 ? 'assistant' : 'user', `Line ${i}`))), delegation(), wait('send'), checkpoint('six-lines')] },
  ...['failure', 'timeout', 'steps', 'unicode', 'failed-result', 'new-binding', 'reconnect', 'progress', 'fallback-title', 'gate-key', 'gate-user', 'gate-reply', 'gate-router', 'gate-deferred'].map(mode => {
    const beginWork = [turn('user', 'Check auth.'), delegation('work', 'Check auth.'), wait('send'), turn('assistant', "I'll check auth.")];
    const routeReplies = [route(tool('start', 'send_message'))];
    if (mode === 'failure') routeReplies.push({ reject: 'Failed after start' });
    else if (mode === 'timeout') routeReplies.push({ hold: 'route' });
    else if (mode === 'steps') routeReplies.push(...Array.from({ length: 5 }, (_, i) => route(tool(`list-${i}`, 'list_sessions'))));
    else routeReplies.push(route(message(mode === 'unicode' ? '界'.repeat(500) : "I'm checking auth.")));
    const steps = [call, ready];
    if (mode === 'timeout') steps.push(turn('user', 'Check auth.'), delegation('work'), wait('route'), advance(60000), wait('send'), resolve('route', { output: [] }));
    else steps.push(...beginWork);
    if (mode === 'failed-result') steps.push(announcement('result', 'failed'), announcement('later'), { op: 'progress', value: { id: 'late-progress', session: 'sess-1', text: 'Do not relay after the result' } }, end, wait('peer.close'), call, ready);
    if (mode === 'new-binding') { routeReplies.push(route(tool('second', 'send_message')), route(message('Checking again.'))); steps.push(turn('user', 'Check again.'), delegation('newer'), wait('send', 2), turn('assistant', 'Okay.'), announcement('result')); }
    if (mode === 'reconnect') steps.push(end, wait('peer.close'), announcement('result'), call, ready, { op: 'progress', value: { id: 'old', session: 'sess-1', text: 'No old binding' } });
    const progress = text => ({ op: 'progress', value: { id: text, session: 'sess-1', text } });
    if (mode === 'progress') steps.push(playback(true), { op: 'progress', value: { id: 'unbound', session: 'other', text: 'Do not send' } }, batch(progress('Old progress'), progress('Latest progress')), checkpoint('gated'), playback(false), progress('Latest progress'), progress('Old progress'), delegation('from-progress'), wait('send', 3), end, wait('peer.close'), call, ready);
    if (mode === 'fallback-title') steps.push({ op: 'snapshot', value: [] }, progress('Checking tests'));
    if (mode === 'gate-key') steps.push(key('down'), progress('Checking tests'), checkpoint('gated'), key('up'));
    if (mode === 'gate-user') steps.push(started('user'), progress('Checking tests'), checkpoint('gated'), turn('user'), turn('assistant'));
    if (mode === 'gate-reply') steps.push(turn('user', 'Status?'), progress('Checking tests'), checkpoint('gated'), advance(5001));
    if (mode === 'gate-router') { routeReplies.push({ hold: 'route' }); steps.push(started('user'), delegation('status'), wait('route', 3), turn('user'), turn('assistant'), progress('Checking tests'), advance(5100), checkpoint('gated'), resolve('route', { output: [message('Still checking.')] }), wait('send', 3)); }
    if (mode === 'gate-deferred') steps.push(progress('Checking tests'), checkpoint('gated'), turn('user', 'Status?'), turn('assistant'));
    steps.push(checkpoint(mode));
    return { name: `work-${mode}`, options: { ...(mode === 'gate-deferred' ? { settings: { ...settings, updates: 'after-you-speak' } } : {}), routeReplies, executeReplies: [{ value: '{"session_id":"sess-1"}' }, { value: '{"session_id":"sess-1"}' }] }, steps };
  }),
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
  if (options.choices) options.choicesLanguages = voiceChoices([]).languages;
  const replies = Object.fromEntries(['connect', 'route', 'execute', 'load'].map(kind => [kind, [...(options[`${kind}Replies`] ?? [])]]));
  function answer(spec, fallback) {
    if (spec?.reject) return Promise.reject(new Error(spec.reject));
    if (spec?.hold) {
      const deferred = Promise.withResolvers();
      holds.set(spec.hold, deferred);
      return deferred.promise;
    }
    return Promise.resolve(spec && 'value' in spec ? spec.value : fallback);
  }
  let focus = 'sess-1';
  let snapshot = options.emptySnapshot ? [] : summaries;
  let choicesCalls = 0;
  let closes = 0;
  let sendFailures = options.sendFailures ?? 0;
  const configured = options.settings ?? settings;
  let currentSettings = { provider: configured.provider, model: configured.model, voice: configured.voice, language: configured.language, key: configured.key, updates: configured.updates };
  const sessions = {
    tools: [...tools, ...(options.extraTools ?? []).map(name => ({ type: 'function', name, description: name, parameters: {} }))], focus: () => focus, snapshot: () => snapshot,
    onChange: changes.on, onAnnouncement: announcements.on, onProgress: progress.on,
    async focusContext() { emit('focusContext'); return answer(options.focusReply); },
    setFocus(value) { emit('setFocus', value ?? null); focus = value; changes.emit(); },
    execute(call, signal, transcript) { signals.execute.push(signal); emit('execute', call, transcript); return answer(replies.execute.shift(), '{}'); },
    delivered(id) { emit('delivered', id); },
    async start() { emit('sessions.start'); return answer(options.startHold ? { hold: options.startHold } : undefined); }, async close() { emit('sessions.close'); },
  };
  const peer = {
    async createOffer(value) { emit('offer', value); return answer(options.offerHold ? { hold: options.offerHold } : undefined, 'offer'); },
    applyAnswer(value) { emit('answer', value); return answer(options.answerHold ? { hold: options.answerHold } : undefined); },
    send(value) { emit('send', value); if (sendFailures-- > 0) throw new Error('dropped'); }, setInputMuted(value) { emit('mute', value); }, setSpeakerSuppressed(value) { emit('suppress', value); },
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
  const engine = createVoiceEngine({ settings: options.settings ?? settings, sessions, broker, async createPeer() { emit('peer.create'); await answer(options.createHold && !closes ? { hold: options.createHold } : undefined); return peer; }, now: () => clock.now, timers: clock,
    ...(options.monitor ? { keys: () => ({ status: { available: false, reason: 'permission', message: 'permission denied' }, onKey: monitorKeys.on, onStatus: monitorStatuses.on,
      arm(armed) { emit('keys.arm', armed); }, async close() { emit('keys.close'); } }) } : {}),
    ...(options.settingsStore ? {
      async loadSettings() { emit('settings.load'); return (await answer(replies.load.shift(), currentSettings)) ?? undefined; },
      ...(options.choices ? { async voiceModels() { choicesCalls++; return [{ provider: settings.provider, id: settings.model, label: `GPT-Live ${choicesCalls}`, login: 'Codex', billing: 'plan', available: true, voices: ['marin'] }]; } } : {}),
      async saveSettings(update) { emit('settings.save', update); if (update.language === null) throw new Error('Could not save.'); currentSettings = { ...currentSettings, ...update }; },
    } : {}),
  });
  const statuses = [];
  engine.onStatus(status => statuses.push(structuredClone(status)));
  await clock.barrier();
  for (const step of script.steps) {
    switch (step.op) {
      case 'batch': for (const nested of step.steps) { if (nested.op === 'data') events.emit(nested.value); else if (nested.op === 'command') engine.dispatch(nested.value); else if (nested.op === 'progress') progress.emit(nested.value); else if (nested.op === 'monitorKey') monitorKeys.emit(nested.value); else throw new Error('Unsupported batch'); } break;
      case 'snapshot': snapshot = step.value; changes.emit(); break;
      case 'command': engine.dispatch(step.value); break;
      case 'data': events.emit(step.value); break;
      case 'playback': playing.emit(step.value); break;
      case 'state': states.emit(step.value); break;
      case 'announcement': announcements.emit(step.value); break;
      case 'progress': progress.emit(step.value); break;
      case 'monitorKey': monitorKeys.emit(step.value); break;
      case 'monitorStatus': monitorStatuses.emit(step.value); break;
      case 'storeSettings': currentSettings = step.value; break;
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
  return { ...script, effects, statuses };
}

const cases = [];
for (const script of scripts) cases.push(await run(script));
const recording = `${JSON.stringify({ original: (await readFile(new URL('../../../migration/ORIGINAL', import.meta.url), 'utf8')).trim(), node: process.versions.node, cases }, null, 2)}\n`;
const output = new URL('../fixtures/engine.json', import.meta.url);
if (process.argv.includes('--check')) assert.equal(recording, await readFile(output, 'utf8'));
else await writeFile(output, recording);
console.log(`${cases.length} engine cases ${process.argv.includes('--check') ? 'reproduced' : 'recorded'}`);
