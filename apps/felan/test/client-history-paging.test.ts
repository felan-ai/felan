import { afterEach, expect, it, vi } from 'vitest';
import type { Execution, Message, SessionSnapshot } from '@felan-ai/session-protocol';
import { readDaemonHistory } from '../src/acp/daemon-session.js';
import { ClientAgentHost } from '../src/client/agent-host.js';
import { joinOlderHistory } from '../src/client/history-join.js';
import type { SessionClient } from '../src/client/client.js';
import { TuiSessionController } from '../src/tui/controller.js';
import { snapshot } from './client-fixtures.js';

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => { for (const cleanup of cleanups.splice(0).reverse()) await cleanup(); });

const user = (id: string): Message => ({ id, entryId: id, role: 'user', timestamp: 1, content: [{ type: 'text', text: id }] });
interface Reply { outcome: 'accepted'; result: { revision: number; branch: string; entries: Message[]; cursor?: string } }
const page = (state: SessionSnapshot, entries: Message[], cursor?: string): Reply =>
  ({ outcome: 'accepted', result: { revision: state.revision, branch: state.branch, entries, ...(cursor ? { cursor } : {}) } });

/** A live session whose newest page is m3..m4. `older` answers a cursor after the request is sent and may change the session first. */
interface Live {
  state: SessionSnapshot; readonly listeners: Set<() => void>;
  append(message: Message): void; switchBranch(entries: Message[], cursor: string): void; older(cursor: string): Promise<Reply>;
}
function session(id: string, older: (cursor: string, live: Live) => Reply): Live {
  const first: SessionSnapshot = { ...snapshot(1), session: id, root: id, branch: 'm4' };
  first.history = { revision: 1, branch: 'm4', entries: [user('m3'), user('m4')], cursor: 'through-m2' };
  const live: Live & { replace(entries: Message[], cursor: string | undefined): void } = {
    state: first, listeners: new Set<() => void>(),
    replace(entries: Message[], cursor: string | undefined) {
      const revision = live.state.revision + 1; const branch = entries.at(-1)!.id;
      live.state = { ...live.state, revision, branch, history: { revision, branch, entries, ...(cursor ? { cursor } : {}) } };
      for (const listener of live.listeners) listener();
    },
    append(message: Message) { live.replace([...live.state.history.entries, message], live.state.history.cursor); },
    switchBranch(entries: Message[], cursor: string) { live.replace(entries, cursor); },
    async older(cursor: string) { await Promise.resolve(); return older(cursor, live); },
  };
  return live;
}

/** Pages m2 then m1, appending a new message before each reply as a running session would. */
function appending(): (cursor: string, live: Live) => Reply {
  let last = 4;
  return (cursor, live) => {
    live.append(user(`m${++last}`));
    return cursor === 'through-m2' ? page(live.state, [user('m2')], 'through-m1') : page(live.state, [user('m1')]);
  };
}

function tui(live: Live) {
  const request = vi.fn(async (op: string, params: { cursor?: string }) => {
    if (op !== 'session.history' || !params.cursor) throw new Error(`Unexpected ${op}`);
    return live.older(params.cursor);
  });
  const client = {
    status: 'ready', capabilities: { operations: ['session.history'] }, request,
    subscribe: (listener: () => void) => { live.listeners.add(listener); return () => live.listeners.delete(listener); },
    readAttachment: (id: string) => id === live.state.session ? { state: { status: 'live', snapshot: live.state } } : undefined,
    attach: vi.fn(async () => ({ outcome: 'accepted' })), detach: vi.fn(async () => {}), close: vi.fn(),
  };
  const controller = new TuiSessionController(client as unknown as SessionClient);
  cleanups.push(() => controller.dispose());
  return { controller, request };
}

it('loads older TUI history while the session appends between pages', async () => {
  const live = session('session', appending());
  const f = tui(live);
  await f.controller.attach('session');
  expect(f.controller.history.map(message => message.id)).toEqual(['m1', 'm2', 'm3', 'm4', 'm5', 'm6']);
  expect(f.controller.notice).toBe('');
  expect(f.request.mock.calls.map(call => call[1])).toEqual([
    { cursor: 'through-m2', limit: 256, revision: 1, branch: 'm4' }, { cursor: 'through-m1', limit: 256, revision: 1, branch: 'm4' }]);
});

it('discards loaded TUI pages and reloads when a branch change removes the entry they precede', async () => {
  const live = session('session', (cursor, current) => {
    if (cursor === 'through-m2') { current.switchBranch([user('x2')], 'through-x1'); return page(current.state, [user('m2')]); }
    return page(current.state, [user('x1')]);
  });
  const f = tui(live);
  await f.controller.attach('session');
  expect(f.controller.history.map(message => message.id)).toEqual(['x1', 'x2']);
  expect(f.controller.notice).toBe('');
});

it('replaces retained copies of reloaded entries whose message IDs changed after a daemon restart', async () => {
  let restarted = false;
  const renamed = (id: string): Message => restarted ? { ...user(id), id: `${id}-restarted` } : user(id);
  const live = session('session', (cursor, current) => cursor === 'through-m2'
    ? page(current.state, [renamed('m2')], 'through-m1') : page(current.state, [renamed('m1')]));
  const f = tui(live);
  await f.controller.attach('session');
  expect(f.controller.history.map(message => message.id)).toEqual(['m1', 'm2', 'm3', 'm4']);
  restarted = true;
  await f.controller.loadHistory();
  expect(f.controller.history.map(message => message.id)).toEqual(['m1-restarted', 'm2-restarted', 'm3', 'm4']);
});

it('reloads instead of leaving a gap when an empty bounded page is replaced by a branch that does not reach the loaded pages', async () => {
  const live = session('session', (cursor, current) => {
    if (cursor === 'through-m4') { current.switchBranch([user('x3'), user('x4')], 'through-x2'); return page(current.state, [user('m3'), user('m4')]); }
    return page(current.state, [user('x1'), user('x2')]);
  });
  live.state = { ...live.state, history: { ...live.state.history, entries: [], cursor: 'through-m4' } };
  const f = tui(live);
  await f.controller.attach('session');
  expect(f.controller.history.map(message => message.id)).toEqual(['x1', 'x2', 'x3', 'x4']);
  expect(f.controller.notice).toBe('');
});

it('joins older pages only where they provably meet the retained transcript', () => {
  const ids = (messages: Message[] | undefined) => messages?.map(message => message.id);
  const stale = (id: string): Message => ({ ...user(id), id: `${id}-stale` });
  expect(ids(joinOlderHistory([user('m1'), user('m2')], [stale('m1'), stale('m2'), user('m3')], 'm3'))).toEqual(['m1', 'm2', 'm3']);
  expect(ids(joinOlderHistory([user('m1')], [user('m2'), user('m3')], 'm3'))).toEqual(['m1', 'm2', 'm3']);
  expect(ids(joinOlderHistory([user('m1')], [user('m2')], 'm2'))).toEqual(['m1', 'm2']);
  expect(joinOlderHistory([user('m1')], [user('x2')], 'm2')).toBeUndefined();
  expect(ids(joinOlderHistory([user('m1')], [], undefined))).toEqual(['m1']);
  expect(joinOlderHistory([user('m1')], [user('x5')], undefined)).toBeUndefined();
  expect(ids(joinOlderHistory([user('m1'), user('m2')], [user('m2'), user('m3')], undefined))).toEqual(['m1', 'm2', 'm3']);
});

it('loads a running child transcript while the child appends between pages', async () => {
  const live = session('child-session', appending());
  const parent = { ...snapshot(), executionsGeneration: '1' };
  const row: Execution = { id: 'child', parent: 'session', label: 'general', description: 'child', state: 'running', createdAt: new Date(0).toISOString(),
    session: { id: 'child-session', parent: 'session', root: 'session' } };
  const request = vi.fn(async (op: string, params: { cursor?: string }) => {
    if (op === 'executions.list') return { outcome: 'accepted', result: { items: [row] } };
    if (op === 'executions.read') return { outcome: 'accepted', result: row };
    if (op === 'session.history' && params.cursor) return live.older(params.cursor);
    throw new Error(`Unexpected ${op}`);
  });
  const client = {
    status: 'ready', capabilities: { operations: ['executions.list', 'executions.read', 'session.history'] }, request,
    readAttachment: (id: string) => id === 'session' ? { state: { status: 'live', snapshot: parent } }
      : id === 'child-session' ? { id: 1, state: { status: 'live', snapshot: live.state } } : undefined,
    subscribe: (listener: () => void) => { live.listeners.add(listener); return () => { live.listeners.delete(listener); }; },
    attach: vi.fn(), detach: vi.fn(),
  } as unknown as ConstructorParameters<typeof ClientAgentHost>[0];
  const host = new ClientAgentHost(client, 'session', () => ({ hideThinking: false, showImages: false, imageWidthCells: 60, outputPad: 1, toolMode: 'grouped' }));
  cleanups.push(() => host.dispose());
  await vi.waitFor(() => expect(host.getLocalSubagent('child')).toBeDefined());
  host.selectAgent('child');
  await vi.waitFor(() => expect(host.getLocalSubagent('child')?.projection?.messages).toHaveLength(6));
  const texts = host.getLocalSubagent('child')!.projection!.messages.map(message => !('content' in message) ? ''
    : typeof message.content === 'string' ? message.content : message.content.map(part => part.type === 'text' ? part.text : '').join(''));
  expect(texts).toEqual(['m1', 'm2', 'm3', 'm4', 'm5', 'm6']);
  expect(host.getStatus()).toBeUndefined();
});

it('reads ACP history pages answered at a newer revision and branch', async () => {
  const live = session('session', appending());
  const start = structuredClone(live.state);
  const client = { request: vi.fn(async (_op: string, params: { cursor: string }) => live.older(params.cursor)) } as unknown as SessionClient;
  expect((await readDaemonHistory(client, 'session', start)).map(message => message.id)).toEqual(['m1', 'm2', 'm3', 'm4']);
});
