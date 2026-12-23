import { describe, expect, it, vi } from 'vitest';
import type { ClientSessionSummary } from '@felan-ai/session-protocol';
import { otherDeviceSessions, sharedHostId } from '../src/client/other-devices.js';

const ownHost = '00000000-0000-4000-8000-00000000000a';
const otherHost = '00000000-0000-4000-8000-00000000000b';
const row = (session: string, host: string): ClientSessionSummary => ({ session, host: { id: host, name: 'Device', kind: 'workstation', teamId: otherHost },
  title: 'Title', directory: 'project', state: 'open', runState: 'idle', updatedAt: 1 });

function daemon({ host = ownHost as string | null, status = 'ready', operations = ['remote.status'], failing = false } = {}) {
  const request = vi.fn(async () => {
    if (failing) throw new Error('Daemon disconnected');
    return { v: 1, re: 'request', outcome: 'accepted', result: host ? { host: { id: host.toUpperCase() } } : {} };
  });
  return { status, capabilities: { operations }, request } as unknown as Parameters<typeof sharedHostId>[0] & { request: typeof request };
}

function account(pages: ClientSessionSummary[][], signedIn = true) {
  let read = 0;
  return {
    current: vi.fn(async () => signedIn ? { apiUrl: 'https://felan.test', user: { id: 'user' } } : undefined),
    sessionPages: vi.fn(async function* (_limit?: number) { for (const page of pages) { read++; yield page; } }),
    get read() { return read; },
  } as unknown as Parameters<typeof otherDeviceSessions>[0] & { read: number; sessionPages: ReturnType<typeof vi.fn>; current: ReturnType<typeof vi.fn> };
}

describe('sessions on other devices', () => {
  it('asks nothing while signed out', async () => {
    const felan = account([[row('one', otherHost)]], false);
    const local = daemon();
    await expect(otherDeviceSessions(felan, local, 50)).resolves.toEqual([]);
    expect(felan.sessionPages).not.toHaveBeenCalled();
    expect(local.request).not.toHaveBeenCalled();
  });

  it('reads one page of the given size and leaves out the sessions this device shares itself', async () => {
    const felan = account([[row('own', ownHost), row('other', otherHost)], [row('later', otherHost)]]);
    const { signal } = new AbortController();
    await expect(otherDeviceSessions(felan, daemon(), 50, signal)).resolves.toEqual([row('other', otherHost)]);
    expect(felan.sessionPages).toHaveBeenCalledExactlyOnceWith(50, signal);
    expect(felan.read).toBe(1);
  });

  it.each([
    ['is not connected', { status: 'connecting' }],
    ['cannot report its sharing', { operations: [] as string[] }],
    ['does not share', { host: null }],
    ['fails to answer', { failing: true }],
  ])('keeps every session when the daemon %s', async (_case, options) => {
    const local = daemon(options);
    await expect(sharedHostId(local)).resolves.toBeUndefined();
    const rows = [row('own', ownHost), row('other', otherHost)];
    await expect(otherDeviceSessions(account([rows]), local, 50)).resolves.toEqual(rows);
  });

  it('returns nothing for an empty list and passes a failed read on', async () => {
    await expect(otherDeviceSessions(account([]), daemon(), 50)).resolves.toEqual([]);
    const failing = account([]);
    // eslint-disable-next-line require-yield
    failing.sessionPages.mockImplementation(async function* () { throw new Error('Felan is unreachable'); });
    await expect(otherDeviceSessions(failing, daemon(), 50)).rejects.toThrow('Felan is unreachable');
  });
});
