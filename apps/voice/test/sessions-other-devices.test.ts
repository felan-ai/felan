import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { voiceSessionRef, type VoiceAnnouncement, type VoiceSessions } from '../src/contracts.js';
import { createVoiceSessions } from '../src/sessions/index.js';
import { call, FakeSessionClient, interaction, message } from './fixtures/sessions-client.js';

const LIST_INTERVAL = 15_000;
const cleanups: VoiceSessions[] = [];
let now = 0;
beforeEach(() => { vi.useFakeTimers(); now = Date.now(); });
afterEach(async () => {
  for (const voice of cleanups.splice(0)) await voice.close();
  vi.useRealTimers();
});

const tick = () => vi.advanceTimersByTimeAsync(2_500);

function sessions(client: FakeSessionClient, focus?: string) {
  const voice = createVoiceSessions({ cwd: '/fixture', client, now: () => now, ...(focus ? { focus: voiceSessionRef(focus) } : {}) });
  cleanups.push(voice);
  const events: VoiceAnnouncement[] = [];
  voice.onAnnouncement(event => events.push(event));
  return { voice, events };
}

describe('voice tools for a session on another device', () => {
  it('lists it with its device, finds it by device and reads Felan’s list only at its own interval', async () => {
    const client = new FakeSessionClient();
    client.add('local', { title: 'Local work' });
    client.addOther('remote', { title: 'Cloud work', run: { id: 'run', state: 'running' } });
    const { voice } = sessions(client);
    const remote = { session_id: 'remote', title: 'Cloud work', state: 'working', detail: '', device: 'Mac mini' };
    const local = { session_id: 'local', title: 'Local work', state: 'idle', detail: '' };
    expect(await call(voice, 'list_sessions', {})).toEqual([remote, local]);
    expect(await call(voice, 'list_sessions', { query: 'mac MINI' })).toEqual([remote]);
    expect(client.otherReads).toBe(1);
    now += LIST_INTERVAL - 1;
    await call(voice, 'list_sessions', {});
    expect(client.otherReads).toBe(1);
    now += 1;
    await call(voice, 'list_sessions', {});
    expect(client.otherReads).toBe(2);
    expect(client.attached).toEqual([]);
  });

  it('keeps the last list while Felan cannot be reached and reads it again afterwards', async () => {
    const client = new FakeSessionClient();
    client.add('local', { title: 'Local work' });
    client.addOther('remote', { title: 'Cloud work' });
    const { voice } = sessions(client);
    const cloud = { session_id: 'remote', title: 'Cloud work', state: 'idle', detail: '', device: 'Mac mini' };
    expect(await call(voice, 'list_sessions', {})).toContainEqual(cloud);
    client.felanOffline = true;
    client.update('remote', { title: 'Renamed elsewhere' });
    now += LIST_INTERVAL;
    expect(await call(voice, 'list_sessions', {})).toContainEqual(cloud);
    expect(client.otherReads).toBe(2);
    client.felanOffline = false;
    now += LIST_INTERVAL;
    expect(await call(voice, 'list_sessions', {})).toContainEqual({ ...cloud, title: 'Renamed elsewhere' });
  });

  it('returns this device’s sessions without waiting for a slow reply from Felan', async () => {
    const client = new FakeSessionClient();
    client.add('local', { title: 'Local work' });
    client.addOther('remote', { title: 'Cloud work' });
    let reply!: () => void;
    const read = client.otherDeviceSessions!;
    client.otherDeviceSessions = () => new Promise(resolve => { reply = () => resolve(read()); });
    const { voice } = sessions(client);
    expect(await call(voice, 'list_sessions', {})).toEqual([{ session_id: 'local', title: 'Local work', state: 'idle', detail: '' }]);
    now += LIST_INTERVAL;
    expect(await call(voice, 'list_sessions', {})).toHaveLength(1);
    expect(client.otherReads).toBe(0);
    reply();
    await vi.advanceTimersByTimeAsync(0);
    expect(await call(voice, 'list_sessions', {})).toHaveLength(2);
    expect(client.otherReads).toBe(1);
  });

  it('reads the newest page from the snapshot and asks only for the pages before it', async () => {
    const client = new FakeSessionClient();
    client.addOther('remote', { title: 'Cloud work', history: { revision: 1, branch: 'branch', cursor: 'stored:5',
      entries: [message('ask', 'user', 'Ship it.'), message('answer', 'assistant', 'Shipped.')] } });
    client.older.set('stored:5', { revision: 1, branch: 'branch', entries: [message('earlier', 'user', 'Earlier ask.')] });
    const { voice } = sessions(client, 'remote');
    expect(await call(voice, 'read_session', { limit: 3 })).toEqual({ session_id: 'remote', messages: [
      { role: 'user', text: 'Earlier ask.' }, { role: 'user', text: 'Ship it.' }, { role: 'assistant', text: 'Shipped.' },
    ] });
    expect(client.requests.map(({ op, params }) => ({ op, params }))).toEqual([
      { op: 'session.history', params: { revision: 1, branch: 'branch', limit: 20, cursor: 'stored:5' } },
    ]);
    await expect(voice.focusContext(new AbortController().signal)).resolves.toEqual({
      ref: voiceSessionRef('remote'), title: 'Cloud work', ask: 'Ship it.', answer: 'Shipped.',
    });
    expect(client.bindings.size).toBe(0);
  });

  it('reads one older page at most and keeps the newest messages when that page cannot be read', async () => {
    const client = new FakeSessionClient();
    client.addOther('remote', { history: { revision: 1, branch: 'branch', cursor: 'stored:5', entries: [message('answer', 'assistant', 'Shipped.')] } });
    client.older.set('stored:5', { revision: 1, branch: 'branch', cursor: 'stored:3', entries: [message('ask', 'user', 'Ship it.')] });
    client.older.set('stored:3', { revision: 1, branch: 'branch', entries: [message('first', 'user', 'Much earlier.')] });
    const { voice } = sessions(client, 'remote');
    expect(await call(voice, 'read_session', {})).toEqual({ session_id: 'remote', messages: [
      { role: 'user', text: 'Ship it.' }, { role: 'assistant', text: 'Shipped.' },
    ] });
    expect(client.requests.map(item => (item.params as { cursor?: string }).cursor)).toEqual(['stored:5']);
    client.failOlderPages = true;
    expect(await call(voice, 'read_session', {})).toEqual({ session_id: 'remote', messages: [{ role: 'assistant', text: 'Shipped.' }] });
  });

  it.each([
    ['offline', 'The device that runs this session is offline.'],
    ['revoked', 'The device that runs this session no longer has access to Felan.'],
    ['needs_update', 'The device that runs this session needs a Felan update first.'],
    ['not_shared', 'This session is no longer shared.'],
    ['closed', 'This session is closed.'],
  ] as const)('says why a %s session takes no message, answer or cancellation, and still reads it', async (reason, error) => {
    const client = new FakeSessionClient();
    client.addOther('remote', { run: { id: 'run', state: 'running' },
      interactions: [interaction('remote', 'deploy', { kind: 'confirm', title: 'Deploy?', message: '' })] });
    client.readOnly.set('remote', reason);
    const { voice } = sessions(client, 'remote');
    const answer = { answers: [{ question: 1, choices: [1] }] };
    expect(await call(voice, 'send_message', { text: 'Go on.' })).toEqual({ error });
    expect(await call(voice, 'answer_question', answer)).toEqual({ error });
    expect(await call(voice, 'cancel_run', { session_id: 'remote' })).toEqual({ error });
    expect(await call(voice, 'read_question', {})).toMatchObject({ session_id: 'remote', questions: [{ number: 1, title: 'Deploy?' }] });
    expect(await call(voice, 'read_session', {})).toEqual({ session_id: 'remote', messages: [] });
    expect(client.requests).toEqual([]);

    client.readOnly.delete('remote');
    expect(await call(voice, 'send_message', { text: 'Go on.' })).toEqual({ session_id: 'remote', delivery: 'steer' });
    expect(await call(voice, 'answer_question', answer)).toEqual({ session_id: 'remote', answered: true });
    expect(await call(voice, 'cancel_run', { session_id: 'remote' })).toEqual({ session_id: 'remote', cancelled: true });
    expect(client.requests.map(item => [item.op, item.session])).toEqual([['steer', 'remote'], ['interaction.answer', 'remote'], ['cancel', 'remote']]);
  });

  it('starts a new session in its own folder, not in a path of the other device, and does not guess that device’s models', async () => {
    const client = new FakeSessionClient();
    client.addOther('remote', { catalog: { tools: [], commands: [], models: [] } });
    const { voice } = sessions(client, 'remote');
    expect(await call(voice, 'switch_model', { model: 'fixture' })).toEqual({
      error: "The models of this session are not known here. Switch the model on the session's own device.",
    });
    expect(await call(voice, 'create_session', { text: 'Start here.' })).toMatchObject({ session_id: 'created-1' });
    expect(client.requests.find(item => item.op === 'sessions.create')?.params).toEqual({ cwd: '/fixture' });
    expect(client.requests.some(item => item.op === 'set_model')).toBe(false);
  });

  it('starts a new session in the folder of a focused session of this device that Felan lists as well', async () => {
    const client = new FakeSessionClient();
    client.addOther('remote', { title: 'Cloud work' });
    client.add('shared', { cwd: '/project' });
    client.alsoListedByFelan.add('shared');
    const { voice } = sessions(client, 'shared');
    expect(await call(voice, 'list_sessions', {})).toEqual([
      { session_id: 'shared', title: 'fixture', state: 'idle', detail: '' },
      { session_id: 'remote', title: 'Cloud work', state: 'idle', detail: '', device: 'Mac mini' },
    ]);
    expect(client.otherReads).toBe(1);
    expect(await call(voice, 'create_session', { text: 'Start here.' })).toMatchObject({ session_id: 'created-1' });
    expect(client.requests.find(item => item.op === 'sessions.create')?.params).toEqual({ cwd: '/project' });
  });

  it('starts a new session without opening the focused one when the list already says that it is elsewhere', async () => {
    const client = new FakeSessionClient();
    client.addOther('remote');
    const { voice } = sessions(client, 'remote');
    await call(voice, 'list_sessions', {});
    client.refuseOpen = true;
    expect(await call(voice, 'create_session', { text: 'Start here.' })).toMatchObject({ session_id: 'created-1' });
    expect(client.attached).toEqual(['created-1']);
    expect(client.requests.find(item => item.op === 'sessions.create')?.params).toEqual({ cwd: '/fixture' });
  });
});

describe('voice watching a session on another device', () => {
  const result = (text: string) => message('result', 'assistant', text, 'stop');

  it('follows a running session, announces its result once and trusts the live state over Felan’s older list', async () => {
    const client = new FakeSessionClient();
    const remote = client.addOther('remote', { title: 'Cloud work', run: { id: 'run', state: 'running' } });
    const { voice, events } = sessions(client);
    await voice.start();
    expect(client.attached).toEqual(['remote']);
    expect(voice.snapshot()).toEqual([{ ref: voiceSessionRef('remote'), title: 'Cloud work', state: 'working', device: 'Mac mini' }]);

    client.update('remote', { run: { id: 'run', state: 'idle' }, history: { ...remote.history, entries: [result('Deployed.')] } });
    await tick();
    expect(events).toEqual([{ id: 'remote:run:run', ref: voiceSessionRef('remote'), title: 'Cloud work', kind: 'finished', text: 'Run finished. Deployed.' }]);
    expect(client.bindings.size).toBe(0);

    await tick();
    await tick();
    expect(client.otherReads).toBe(1);
    expect(client.attached).toEqual(['remote']);
    expect(events).toHaveLength(1);
    expect(voice.snapshot()).toEqual([{ ref: voiceSessionRef('remote'), title: 'Cloud work', state: 'idle', device: 'Mac mini' }]);

    now += LIST_INTERVAL;
    await tick();
    expect(client.otherReads).toBe(2);
    expect(client.attached).toEqual(['remote']);
    expect(events).toHaveLength(1);
  });

  it('follows a session whose list arrives after the first poll, as a reply from Felan does', async () => {
    const client = new FakeSessionClient();
    const remote = client.addOther('remote', { title: 'Cloud work', run: { id: 'run', state: 'running' } });
    const read = client.otherDeviceSessions!;
    let reply!: () => void;
    client.otherDeviceSessions = () => new Promise(resolve => { reply = () => resolve(read()); });
    const { voice, events } = sessions(client);
    await voice.start();
    expect(voice.snapshot()).toEqual([]);
    expect(client.attached).toEqual([]);
    reply();
    await tick();
    expect(client.attached).toEqual(['remote']);
    client.update('remote', { run: { id: 'run', state: 'idle' }, history: { ...remote.history, entries: [result('Deployed.')] } });
    await tick();
    expect(events.map(event => [event.id, event.text])).toEqual([['remote:run:run', 'Run finished. Deployed.']]);
  });

  it('keeps working on this device’s sessions while a session elsewhere is still opening', async () => {
    const client = new FakeSessionClient();
    const local = client.add('local', { title: 'Local work', run: { id: 'local-run', state: 'running' } });
    const remote = client.addOther('remote', { title: 'Cloud work', run: { id: 'run', state: 'running' } });
    client.holdOpens = true;
    const { voice, events } = sessions(client);
    await voice.start();
    expect(client.attached).toEqual(['local', 'remote']);
    expect(client.bindings).toEqual(new Set(['local']));

    expect(await call(voice, 'read_session', { session_id: 'local' })).toEqual({ session_id: 'local', messages: [] });
    client.update('local', { run: { id: 'local-run', state: 'idle' }, history: { ...local.history, entries: [result('Local done.')] } });
    await tick();
    await tick();
    expect(events.map(event => event.id)).toEqual(['local:run:local-run']);
    expect(client.attached).toEqual(['local', 'remote']);

    // A tool that needs the session waits for the open that is already under way.
    const reading = call(voice, 'read_session', { session_id: 'remote' });
    await vi.advanceTimersByTimeAsync(0);
    client.releaseOpens();
    expect(await reading).toEqual({ session_id: 'remote', messages: [] });
    expect(client.attached).toEqual(['local', 'remote']);

    client.update('remote', { run: { id: 'run', state: 'idle' }, history: { ...remote.history, entries: [result('Deployed.')] } });
    await tick();
    expect(events.map(event => event.id)).toEqual(['local:run:local-run', 'remote:run:run']);
  });

  it.each([
    ['never ran', { state: 'idle' as const }],
    ['last ran an older run', { id: 'older', state: 'idle' as const }],
  ])('waits for a run it started in a session that %s until Felan’s copy shows the run', async (_case, run) => {
    const client = new FakeSessionClient();
    const remote = client.addOther('remote', { title: 'Cloud work', run });
    client.storedCopyLags = true;
    const { voice, events } = sessions(client);
    await voice.start();
    expect(await call(voice, 'send_message', { session_id: 'remote', text: 'Deploy it.' })).toEqual({ session_id: 'remote', delivery: 'prompt' });
    await tick();
    await tick();
    expect(events).toEqual([]);
    expect(client.bindings).toEqual(new Set(['remote']));

    client.update('remote', { run: { id: 'run-1', state: 'running' } });
    await tick();
    expect(events).toEqual([]);
    client.update('remote', { run: { id: 'run-1', state: 'idle' }, history: { ...remote.history, entries: [result('Deployed.')] } });
    await tick();
    expect(events).toEqual([{ id: 'remote:run:run-1', ref: voiceSessionRef('remote'), title: 'Cloud work', kind: 'finished', text: 'Run finished. Deployed.' }]);
    expect(client.bindings.size).toBe(0);
  });

  it('stops waiting after a minute for a run that Felan’s copy never shows', async () => {
    const client = new FakeSessionClient();
    client.addOther('remote', { title: 'Cloud work' });
    client.storedCopyLags = true;
    const { voice, events } = sessions(client);
    await voice.start();
    await call(voice, 'send_message', { session_id: 'remote', text: 'Deploy it.' });
    await vi.advanceTimersByTimeAsync(57_500);
    expect(client.bindings).toEqual(new Set(['remote']));
    await vi.advanceTimersByTimeAsync(5_000);
    expect(client.bindings.size).toBe(0);
    expect(events).toEqual([]);
  });

  it('announces a run that ends while Felan cannot be reached, once the session can be read again', async () => {
    const client = new FakeSessionClient();
    const remote = client.addOther('remote', { title: 'Cloud work', run: { id: 'run', state: 'running' } });
    const { voice, events } = sessions(client);
    await voice.start();
    await tick();
    client.felanOffline = true;
    client.recovering.add('remote');
    client.update('remote', { run: { id: 'run', state: 'idle' }, history: { ...remote.history, entries: [result('Deployed.')] } });
    now += LIST_INTERVAL;
    await tick();
    now += LIST_INTERVAL;
    await tick();
    expect(events).toEqual([]);
    expect(client.bindings).toEqual(new Set(['remote']));

    // Felan's list can be read again before the session is. It says that the run ended, not how.
    client.felanOffline = false;
    now += LIST_INTERVAL;
    await tick();
    await tick();
    expect(voice.snapshot()).toEqual([{ ref: voiceSessionRef('remote'), title: 'Cloud work', state: 'idle', device: 'Mac mini' }]);
    expect(events).toEqual([]);
    expect(client.bindings).toEqual(new Set(['remote']));

    client.recovering.delete('remote');
    await tick();
    expect(events).toEqual([{ id: 'remote:run:run', ref: voiceSessionRef('remote'), title: 'Cloud work', kind: 'finished', text: 'Run finished. Deployed.' }]);
    expect(client.bindings.size).toBe(0);
  });

  it('lets Felan’s list end a run after a minute without the session’s snapshot', async () => {
    const client = new FakeSessionClient();
    client.addOther('remote', { title: 'Cloud work', run: { id: 'run', state: 'running' } });
    const { voice, events } = sessions(client);
    await voice.start();
    await tick();
    client.recovering.add('remote');
    client.update('remote', { run: { id: 'run', state: 'idle' } });
    now += LIST_INTERVAL;
    await vi.advanceTimersByTimeAsync(57_500);
    expect(events).toEqual([]);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(events.map(event => [event.id, event.text])).toEqual([['remote:run:run', 'Run finished.']]);
    expect(client.detached).toEqual(['remote']);
  });

  it('does not try again to open a session while Felan’s list cannot be read', async () => {
    const client = new FakeSessionClient();
    client.addOther('remote', { run: { id: 'run', state: 'running' } });
    client.refuseOpen = true;
    const { voice } = sessions(client);
    await voice.start();
    client.felanOffline = true;
    for (let read = 0; read < 3; read++) { now += LIST_INTERVAL; await tick(); }
    expect(client.otherReads).toBe(4);
    expect(client.attached).toEqual(['remote']);
    client.felanOffline = false;
    now += LIST_INTERVAL;
    await tick();
    expect(client.attached).toEqual(['remote', 'remote']);
  });

  it('announces each run of a session it cannot open, and tries to open it once for each read of Felan’s list', async () => {
    const client = new FakeSessionClient();
    client.add('local', { title: 'Local work', run: { id: 'local-run', state: 'running' } });
    client.addOther('remote', { title: 'Cloud work', run: { state: 'running' } });
    client.refuseOpen = true;
    const { voice, events } = sessions(client);
    await voice.start();
    await tick();
    await tick();
    expect(client.attached).toEqual(['local', 'remote']);
    expect(voice.snapshot().map(session => [session.ref.session, session.state])).toEqual([['remote', 'working'], ['local', 'working']]);

    const finish = async (activity: number) => {
      client.update('remote', { run: { state: 'idle' } });
      client.activity.set('remote', activity);
      now += LIST_INTERVAL;
      await tick();
    };
    await finish(10);
    client.update('remote', { run: { state: 'running' } });
    now += LIST_INTERVAL;
    await tick();
    await tick();
    await finish(20);
    expect(events.map(event => [event.id, event.text])).toEqual([['remote:run:10', 'Run finished.'], ['remote:run:20', 'Run finished.']]);
    expect(client.attached).toEqual(['local', 'remote', 'remote']);
  });

  it('gives a slot to a run on this device when sessions elsewhere hold all eight, and keeps the focused one', async () => {
    const client = new FakeSessionClient();
    for (let i = 0; i < 8; i++) client.addOther(`remote-${i}`, { run: { id: `run-${i}`, state: 'running' } });
    const { voice } = sessions(client, 'remote-7');
    await voice.start();
    await tick();
    expect(client.bindings.size).toBe(8);
    client.add('local', { run: { id: 'local-run', state: 'running' } });
    await tick();
    expect(client.bindings.size).toBe(8);
    expect(client.bindings.has('local')).toBe(true);
    expect(client.bindings.has('remote-7')).toBe(true);
    expect(client.detached).toHaveLength(1);
    expect(client.peak).toBe(8);
  });

  it('gives a slot to a run on this device even when the focused session elsewhere is waiting for one', async () => {
    const client = new FakeSessionClient();
    for (let i = 0; i < 8; i++) client.addOther(`remote-${i}`, { run: { id: `run-${i}`, state: 'running' } });
    const { voice } = sessions(client);
    await voice.start();
    await tick();
    client.addOther('remote-8', { run: { id: 'run-8', state: 'running' } });
    voice.setFocus(voiceSessionRef('remote-8'));
    client.add('local', { run: { id: 'local-run', state: 'running' } });
    now += LIST_INTERVAL;
    await tick();
    await tick();
    expect(client.bindings.has('local')).toBe(true);
    expect(client.bindings.size).toBe(8);
  });

  it('opens sessions again after the client dropped them, as it does when the account changes', async () => {
    const client = new FakeSessionClient();
    for (let i = 0; i < 8; i++) client.addOther(`remote-${i}`, { run: { id: `run-${i}`, state: 'running' } });
    const { voice } = sessions(client);
    await voice.start();
    await tick();
    expect(client.bindings.size).toBe(8);
    client.bindings.clear();
    await tick();
    expect(client.bindings.size).toBe(8);
    expect(client.attached).toHaveLength(16);
  });

  it('ends an open whose session was released in the meantime, so that no attachment is left without an owner', async () => {
    const client = new FakeSessionClient();
    client.addOther('remote', { run: { id: 'run', state: 'running' } });
    client.holdOpens = true;
    const { voice } = sessions(client);
    await voice.start();
    expect(client.attached).toEqual(['remote']);
    await voice.close();
    expect(client.detached).toEqual([]);
    client.releaseOpens();
    await vi.advanceTimersByTimeAsync(0);
    expect(client.bindings.size).toBe(0);
    expect(client.detached).toEqual(['remote']);
  });

  it('opens a blocked session again when it is needed, because a stored session does not recover on its own', async () => {
    const client = new FakeSessionClient();
    client.addOther('remote', { run: { id: 'run', state: 'running' }, history: { revision: 1, branch: 'branch',
      entries: [message('answer', 'assistant', 'Still deploying.')] } });
    const { voice } = sessions(client, 'remote');
    await voice.start();
    expect(client.attached).toEqual(['remote']);
    client.blocked.add('remote');
    expect(await call(voice, 'read_session', {})).toEqual({ session_id: 'remote', messages: [{ role: 'assistant', text: 'Still deploying.' }] });
    expect(client.detached).toEqual(['remote']);
    expect(client.attached).toEqual(['remote', 'remote']);
  });
});
