import { vi } from 'vitest';
import type { StoredWire, StoredWireHandlers } from '@felan-ai/session-client';
import {
  ROW_SCHEMA_VERSION, type ClientCommandAccepted, type ClientCommandOutcomes, type ClientCommandRequest, type ClientOpenSession, type ClientRowsAfter,
  type ClientRowsBefore, type ClientSessionArchive, type ClientStoredHost, type ClientStoredRow, type OperationResult, type RemoteCommand,
} from '@felan-ai/session-protocol';

export const session = '00000000-0000-4000-8000-0000000000ab';
export const otherSession = '00000000-0000-4000-8000-0000000000cd';
export const requestId = '0199e6a4-8c1a-7c3e-9b1d-000000000001';
type Command = Exclude<RemoteCommand, { op: 'sessions.create' }>;
export const commands = [
  { op: 'prompt', params: { text: 'Prompt' }, result: { runId: 'run' } },
  { op: 'steer', params: { text: 'Steer' }, result: { itemId: 'steering' } },
  { op: 'follow_up', params: { text: 'Follow up' }, result: { status: 'handled' } },
  { op: 'command.invoke', params: { name: 'command', arguments: 'argument', delivery: 'steer' }, result: { status: 'started', runId: 'run' } },
  { op: 'cancel', params: { runId: 'run' }, result: {} },
  { op: 'interaction.answer', params: { interactionId: 'question', answer: { kind: 'confirm', confirmed: true } }, result: {} },
  { op: 'set_model', params: { provider: 'provider', id: 'model' }, result: {} },
  { op: 'set_thinking', params: { thinking: 'low' }, result: {} },
  { op: 'compact', params: { method: 'summary', instructions: 'Keep decisions' }, result: { runId: 'compaction' } },
] satisfies { [O in Command['op']]: Pick<Extract<Command, { op: O }>, 'op' | 'params'> & { result: OperationResult<O> } }[Command['op']][];

export const host: ClientStoredHost = { id: otherSession, teamId: otherSession, name: 'Other device', kind: 'workstation', status: 'online',
  capabilities: { operations: ['sessions.create', ...commands.map(({ op }) => op)], interactionKinds: [] } };
export const message = (seq: number): ClientStoredRow => ({ schemaVersion: ROW_SCHEMA_VERSION, session, seq, rev: 1, occurredAt: seq,
  change: { type: 'message.completed', message: { id: `m-${seq}`, entryId: `e-${seq}`, role: 'assistant', timestamp: seq, content: [{ type: 'text', text: `row ${seq}` }] } } });
export const opened = (id = session): ClientOpenSession => ({ host, session: { session: id, title: 'Stored title', lastSeq: 4, directory: 'project',
  updatedAt: 4, shared: true, runState: 'idle', state: 'open' },
  page: { rows: [message(3), { ...message(4), schemaVersion: ROW_SCHEMA_VERSION + 1 }], more: true } });

export class FakeWire implements StoredWire {
  readonly channels = new Map<string, StoredWireHandlers>();
  readonly pending = new Map<string, RemoteCommand['op']>();
  open = vi.fn(async (id: string, _options: { limit: number; signal?: AbortSignal }): Promise<ClientOpenSession> => opened(id));
  rowsAfter = vi.fn(async (id: string, _after: number): Promise<ClientRowsAfter> => ({ ...opened(id), rows: [], more: false }));
  rowsBefore = vi.fn(async (_id: string, _before: number, _options: { limit: number; signal?: AbortSignal }): Promise<ClientRowsBefore> =>
    ({ rows: [message(2)], more: false, archived: true }));
  archive = vi.fn(async (_id: string, _before: number): Promise<ClientSessionArchive> => ({ rows: [message(1)], more: false }));
  send = vi.fn(async ({ id, command }: ClientCommandRequest): Promise<ClientCommandAccepted> => {
    this.pending.set(id, command.op);
    if ('session' in command) this.channels.get(command.session)?.outcome({ id, state: 'completed' });
    return { id, state: 'pending', expiresAt: 1 };
  });
  outcomes = vi.fn(async (ids: readonly string[]): Promise<ClientCommandOutcomes> => ({ commands: ids.flatMap(id => {
    const command = commands.find(({ op }) => op === this.pending.get(id));
    return command ? [{ id, op: command.op, state: 'completed', outcome: { v: 1, re: id, outcome: 'accepted', result: command.result } }] : [];
  }) }));
  watch = vi.fn();
  close = vi.fn((id: string) => { this.channels.delete(id); });
  subscribe = vi.fn((id: string, handlers: StoredWireHandlers) => {
    this.channels.set(id, handlers);
    handlers.status('joined');
    return { close: () => this.close(id), setWatching: (watching: boolean) => this.watch(id, watching) };
  });
}
