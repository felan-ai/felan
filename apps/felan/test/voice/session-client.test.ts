import { describe, expect, it, vi } from 'vitest';
import type { ResponseFor } from '@felan-ai/session-protocol';
import type { SessionClient } from '../../src/client/client.js';
import type { AttachmentState, Sessions } from '../../src/client/sessions.js';
import type { StoredSource } from '../../src/client/stored-source.js';
import { voiceSessionClient } from '../../src/voice/session-client.js';
import { snapshot } from '../client-fixtures.js';

const rejected = (code: string) => ({ v: 1 as const, re: 'request', outcome: 'rejected' as const, error: { code, message: code, retryable: false } });

function source(name: string, known: readonly string[], stored?: AttachmentState['stored']) {
  const attachments = new Map<string, AttachmentState>();
  return {
    attach: vi.fn(async (session: string): Promise<ResponseFor<'attach'>> => {
      if (!known.includes(session)) return rejected('not_found');
      const state = { status: 'live' as const, snapshot: { ...snapshot(), session } };
      attachments.set(session, { id: name, session, state, ...(stored ? { stored } : {}) });
      return { v: 1, re: name, outcome: 'accepted', result: { attachmentId: name, snapshot: state.snapshot } };
    }),
    detach: vi.fn(async (session: string): Promise<ResponseFor<'detach'>> => {
      attachments.delete(session);
      return { v: 1, re: name, outcome: 'accepted', result: {} };
    }),
    retryAttach: vi.fn(async () => rejected('unavailable')),
    readAttachment: (session: string) => attachments.get(session),
    clear: () => attachments.clear(),
    operations: () => [],
    request: vi.fn(async () => ({ v: 1, re: name, outcome: 'accepted', result: {} })) as unknown as Sessions['request'] & ReturnType<typeof vi.fn>,
    subscribe: vi.fn(() => () => {}),
  };
}

function fixture() {
  const local = { ...source('local', ['here']), status: 'ready', reconnection: undefined as { attempt: number; retryAt: number } | undefined,
    capabilities: { operations: ['host.voice.connect'] }, connect: vi.fn(async () => {}), close: vi.fn() };
  const other = source('stored', ['elsewhere'], { host: { name: 'Mac mini', kind: 'workstation', status: 'online' }, partial: false, unavailable: [],
    unreadable: { newer: false, invalid: false } });
  const stored = { sessions: other, reset: vi.fn(async () => { other.clear(); }), close: vi.fn(async () => {}) } satisfies StoredSource;
  const account = {
    current: vi.fn(async (): Promise<{ apiUrl: string; user: { id: string } } | undefined> => user('first')),
    sessionPages: vi.fn(async function* (_limit?: number, _signal?: AbortSignal) { yield [] as never[]; }),
  };
  const voice = voiceSessionClient(local as unknown as SessionClient, account as never, stored);
  return { local, other, stored, account, voice };
}

const user = (id: string) => ({ apiUrl: 'https://felan.test', user: { id } });

describe('voice session client', () => {
  it('reaches a session on this device through the daemon and any other through Felan', async () => {
    const { local, other, voice } = fixture();
    await expect(voice.attach('here')).resolves.toMatchObject({ outcome: 'accepted', result: { attachmentId: 'local' } });
    expect(other.attach).not.toHaveBeenCalled();
    await expect(voice.attach('elsewhere')).resolves.toMatchObject({ outcome: 'accepted', result: { attachmentId: 'stored' } });
    expect(local.attach).toHaveBeenLastCalledWith('elsewhere');
    await expect(voice.attach('missing')).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'not_found' } });

    expect(voice.readAttachment('here')).toMatchObject({ state: { status: 'live' } });
    expect(voice.readAttachment('here')?.stored).toBeUndefined();
    expect(voice.readAttachment('elsewhere')?.stored).toMatchObject({ host: { name: 'Mac mini' } });

    await voice.request('prompt', { text: 'Here' }, { session: 'here' });
    await voice.request('prompt', { text: 'There' }, { session: 'elsewhere' });
    await voice.request('sessions.list', { limit: 50 });
    expect(local.request.mock.calls).toEqual([['prompt', { text: 'Here' }, { session: 'here' }], ['sessions.list', { limit: 50 }, undefined]]);
    expect(other.request.mock.calls).toEqual([['prompt', { text: 'There' }, { session: 'elsewhere' }]]);

    await voice.detach('elsewhere');
    await voice.detach('here');
    expect(other.detach).toHaveBeenCalledExactlyOnceWith('elsewhere');
    expect(local.detach).toHaveBeenCalledExactlyOnceWith('here');
  });

  it.each([['voice', true], ['headless', false], [undefined, false]] as const)('sends prompt context only to a daemon that took it as a voice client (%s)', (kind, keeps) => {
    const { local, voice } = fixture();
    Object.assign(local, { kind });
    expect(voice.keepsPromptContext?.()).toBe(keeps);
  });

  it('reports the daemon connection, not Felan’s, and asks Felan for one short page of other sessions', async () => {
    const { local, account, voice } = fixture();
    const listener = vi.fn();
    voice.subscribe(listener);
    expect(local.subscribe).toHaveBeenCalledExactlyOnceWith(listener);
    expect(voice).toMatchObject({ status: 'ready', capabilities: { operations: ['host.voice.connect'] } });
    local.status = 'connecting';
    local.reconnection = { attempt: 2, retryAt: 9 };
    expect(voice).toMatchObject({ status: 'connecting', reconnection: { attempt: 2, retryAt: 9 } });
    await voice.connect();
    expect(local.connect).toHaveBeenCalledOnce();

    await expect(voice.otherDeviceSessions!()).resolves.toEqual([]);
    expect(account.sessionPages).toHaveBeenCalledExactlyOnceWith(50, expect.any(AbortSignal));
  });

  it('asks only the daemon while signed out, so an unknown session gets the daemon’s own answer', async () => {
    const { local, other, account, voice } = fixture();
    account.current.mockResolvedValue(undefined);
    await expect(voice.attach('elsewhere')).resolves.toMatchObject({ outcome: 'rejected', error: { code: 'not_found' } });
    await expect(voice.attach('here')).resolves.toMatchObject({ outcome: 'accepted', result: { attachmentId: 'local' } });
    expect(local.attach.mock.calls).toEqual([['elsewhere'], ['here']]);
    expect(other.attach).not.toHaveBeenCalled();
    await expect(voice.otherDeviceSessions!()).resolves.toEqual([]);
    expect(account.sessionPages).not.toHaveBeenCalled();
  });

  it('closes the sessions that another account opened when the user signs out or signs in as someone else', async () => {
    const { stored, account, voice } = fixture();
    await voice.attach('elsewhere');
    await voice.otherDeviceSessions!();
    expect(stored.reset).not.toHaveBeenCalled();

    account.current.mockResolvedValue(user('second'));
    await voice.otherDeviceSessions!();
    expect(stored.reset).toHaveBeenCalledOnce();
    await voice.attach('elsewhere');
    expect(stored.reset).toHaveBeenCalledOnce();

    account.current.mockResolvedValue(undefined);
    await voice.attach('here');
    expect(stored.reset).toHaveBeenCalledTimes(2);
    await voice.otherDeviceSessions!();
    expect(stored.reset).toHaveBeenCalledTimes(2);
  });

  it('does not hand voice the earlier account’s list again when the first read for a new account fails', async () => {
    const { account, voice } = fixture();
    await voice.otherDeviceSessions!();
    account.current.mockResolvedValue(user('second'));
    // eslint-disable-next-line require-yield
    account.sessionPages.mockImplementation(async function* () { throw new Error('Felan is unreachable'); });
    await expect(voice.otherDeviceSessions!()).resolves.toEqual([]);
    await expect(voice.otherDeviceSessions!()).rejects.toThrow('Felan is unreachable');
  });

  it('ends a list request that is in flight when it closes, so the request does not keep the process alive', async () => {
    const { account, voice } = fixture();
    let signal: AbortSignal | undefined;
    // eslint-disable-next-line require-yield
    account.sessionPages.mockImplementation(async function* (_limit?: number, given?: AbortSignal) {
      signal = given;
      await new Promise((_resolve, reject) => given!.addEventListener('abort', () => reject(new Error('cancelled'))));
    });
    const listing = voice.otherDeviceSessions!();
    await vi.waitFor(() => expect(signal).toBeDefined());
    expect(signal!.aborted).toBe(false);
    voice.close();
    await expect(listing).rejects.toThrow('cancelled');
  });

  it('closes the daemon client and the connection to Felan, even if one of them fails', async () => {
    const first = fixture();
    first.voice.close();
    expect(first.local.close).toHaveBeenCalledOnce();
    expect(first.stored.close).toHaveBeenCalledOnce();

    const second = fixture();
    second.stored.close.mockRejectedValueOnce(new Error('Already closed'));
    second.voice.close();
    await Promise.resolve();
    expect(second.local.close).toHaveBeenCalledOnce();

    const third = fixture();
    third.local.close.mockImplementationOnce(() => { throw new Error('Socket failed'); });
    expect(() => third.voice.close()).toThrow('Socket failed');
    expect(third.stored.close).toHaveBeenCalledOnce();
  });
});
