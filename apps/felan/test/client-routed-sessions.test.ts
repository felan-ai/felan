import { describe, expect, it, vi } from 'vitest';
import type { Operation, ResponseFor } from '@felan-ai/session-protocol';
import { RoutedSessions } from '../src/client/routed-sessions.js';
import type { AttachmentState, Sessions } from '../src/client/sessions.js';
import { snapshot } from './client-fixtures.js';

const session = 'session';
const rejected = (re: string, code: string, outcome: 'rejected' | 'indeterminate' = 'rejected') =>
  ({ v: 1 as const, re, outcome, error: { code, message: `${re}: ${code}`, retryable: false } });

class Source implements Sessions {
  readonly attachments = new Map<string, AttachmentState>();
  readonly listeners = new Set<() => void>();
  failure?: ReturnType<typeof rejected>;

  constructor(readonly name: string, private readonly allowed: Operation[]) {}

  attach = vi.fn(async (id: string, _options?: Parameters<Sessions['attach']>[1]): Promise<ResponseFor<'attach'>> => {
    if (this.failure) return this.failure;
    const state = { status: 'live' as const, snapshot: { ...snapshot(), session: id } };
    const attachment = { id: this.name, session: id, state };
    this.attachments.set(id, attachment);
    this.change();
    return { v: 1, re: this.name, outcome: 'accepted', result: { attachmentId: this.name, snapshot: state.snapshot } };
  });
  readAttachment = vi.fn((id: string) => this.attachments.get(id));
  operations = vi.fn((_id: string) => this.allowed);
  openWorkspace = vi.fn<Sessions['openWorkspace']>(() => { throw new Error('No workspace transport in this fixture'); });
  request = vi.fn<Sessions['request']>(async () => rejected(this.name, 'unavailable'));
  detach = vi.fn(async (id: string): Promise<ResponseFor<'detach'>> => {
    this.attachments.delete(id);
    this.change();
    return { v: 1, re: this.name, outcome: 'accepted', result: {} };
  });
  retryAttach = vi.fn(async (_id: string) => rejected(this.name, 'forbidden'));
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  }
  change(): void { for (const listener of this.listeners) listener(); }
}

function fixture() {
  const local = new Source('local', ['prompt', 'session.tree']);
  const stored = new Source('stored', ['prompt', 'session.history']);
  const sessions = new RoutedSessions(local, stored);
  return { local, stored, sessions };
}

describe('RoutedSessions', () => {
  it('uses the local attachment without opening its stored copy', async () => {
    const { local, stored, sessions } = fixture();
    expect(await sessions.attach(session)).toMatchObject({ re: 'local', outcome: 'accepted' });
    expect(stored.attach).not.toHaveBeenCalled();
    expect(sessions.readAttachment(session)).toBe(local.attachments.get(session));
    expect(sessions.operations(session)).toEqual(['prompt', 'session.tree']);
    expect(await sessions.request('prompt', { text: 'Hi' }, { session })).toHaveProperty('re', 'local');
    expect(await sessions.retryAttach(session)).toHaveProperty('re', 'local');
    expect(await sessions.detach(session)).toHaveProperty('re', 'local');
  });

  it('falls back after local not_found and routes by the stored attachment until it detaches', async () => {
    const { local, stored, sessions } = fixture();
    local.failure = rejected('local', 'not_found');
    expect(await sessions.attach(session)).toMatchObject({ re: 'stored', outcome: 'accepted' });
    expect(local.attach).toHaveBeenCalledBefore(stored.attach);
    await expect(sessions.attach(session)).rejects.toThrow('Session already attached');
    expect(sessions.readAttachment(session)).toBe(stored.attachments.get(session));
    expect(sessions.operations(session)).toEqual(['prompt', 'session.history']);
    const params = { text: 'Hi' };
    const options = { session, id: 'command-id' };
    expect(await sessions.request('prompt', params, options)).toHaveProperty('re', 'stored');
    expect(stored.request).toHaveBeenCalledExactlyOnceWith('prompt', params, options);
    expect(await sessions.request('sessions.list', {})).toHaveProperty('re', 'local');
    expect(await sessions.request('session.delete', {}, { session: 'unattached' })).toHaveProperty('re', 'local');
    const retry = rejected('stored', 'authentication_required');
    stored.retryAttach.mockResolvedValueOnce(retry);
    expect(await sessions.retryAttach(session)).toBe(retry);
    expect(await sessions.detach(session)).toHaveProperty('re', 'stored');
    expect(sessions.readAttachment(session)).toBeUndefined();
    expect(await sessions.request('prompt', params, options)).toHaveProperty('re', 'local');
  });

  it('keeps the original not_found when the stored copy is missing or the client is signed out', async () => {
    const { local, stored, sessions } = fixture();
    local.failure = rejected('local', 'not_found');
    stored.failure = rejected('stored', 'not_found');
    expect(await sessions.attach(session)).toBe(local.failure);
    expect(stored.attach).toHaveBeenCalledExactlyOnceWith(session);
    expect(await new RoutedSessions(local).attach(session)).toBe(local.failure);
    expect(stored.attach).toHaveBeenCalledOnce();
    expect(sessions.readAttachment(session)).toBeUndefined();
  });

  it.each([{ sessionDir: '/legacy' }, { requirePolicy: 'acp-strict' }] as const)('stays local for %j', async options => {
    const { local, stored, sessions } = fixture();
    local.failure = rejected('local', 'not_found');
    expect(await sessions.attach(session, options)).toBe(local.failure);
    expect(local.attach).toHaveBeenCalledExactlyOnceWith(session, options);
    expect(stored.attach).not.toHaveBeenCalled();
  });

  it('does not replace other local or stored failures', async () => {
    const { local, stored, sessions } = fixture();
    for (const reply of [rejected('local', 'forbidden'), rejected('local', 'not_found', 'indeterminate')]) {
      local.failure = reply;
      expect(await sessions.attach(session)).toBe(reply);
    }
    const localError = new Error('Local failed');
    local.attach.mockRejectedValueOnce(localError);
    await expect(sessions.attach(session)).rejects.toBe(localError);
    expect(stored.attach).not.toHaveBeenCalled();
    local.failure = rejected('local', 'not_found');
    stored.failure = rejected('stored', 'forbidden');
    expect(await sessions.attach(session)).toBe(stored.failure);
    const remoteError = new Error('Stored failed');
    stored.attach.mockRejectedValueOnce(remoteError);
    await expect(sessions.attach(session)).rejects.toBe(remoteError);
  });

  it('listens to both sources until unsubscribed', () => {
    const { local, stored, sessions } = fixture();
    const changed = vi.fn();
    const unsubscribe = sessions.subscribe(changed);
    local.change();
    stored.change();
    expect(changed).toHaveBeenCalledTimes(2);
    unsubscribe();
    local.change();
    stored.change();
    expect(changed).toHaveBeenCalledTimes(2);
  });
});
