import type {
  ClientCommandAccepted, ClientCommandOutcomes, ClientCommandRequest, ClientOpenSession,
  ClientRowsAfter, ClientRowsBefore, ClientSessionArchive, RealtimeNotification, TextStreamEvent,
} from '@felan-ai/session-protocol';

export interface StoredWire {
  open(session: string, options: { limit: number; signal?: AbortSignal }): Promise<ClientOpenSession>;
  rowsAfter(session: string, after: number, options: { limit: number; signal?: AbortSignal }): Promise<ClientRowsAfter>;
  rowsBefore(session: string, before: number, options: { limit: number; signal?: AbortSignal }): Promise<ClientRowsBefore>;
  archive(session: string, before: number, options: { limit: number; signal?: AbortSignal }): Promise<ClientSessionArchive>;
  send(request: ClientCommandRequest, options?: { signal?: AbortSignal }): Promise<ClientCommandAccepted>;
  outcomes(ids: readonly string[], options?: { signal?: AbortSignal }): Promise<ClientCommandOutcomes>;
  subscribe(session: string, handlers: StoredWireHandlers): StoredSubscription;
}

export interface StoredWireHandlers {
  events(payload: Extract<RealtimeNotification, { event: 'events' }>['payload']): void;
  text(event: TextStreamEvent): void;
  outcome(payload: Extract<RealtimeNotification, { event: 'outcome' }>['payload']): void;
  status(status: 'joined' | 'lost', detail?: { denied: true }): void;
}

export interface StoredSubscription {
  setWatching(watching: boolean): void;
  close(): void;
}

export type StoredWireErrorCode = 'unauthorized' | 'forbidden' | 'not_found' | 'unsupported' | 'invalid_request'
  | 'conflict' | 'not_shared' | 'host_offline' | 'limit_reached' | 'rate_limited' | 'unavailable';

const messages: Record<StoredWireErrorCode, string> = {
  unauthorized: 'Sign in to access stored sessions.',
  forbidden: 'You do not have access to this resource.',
  not_found: 'The requested resource was not found.',
  unsupported: 'This Felan install does not support stored sessions.',
  invalid_request: 'The stored session request is invalid.',
  conflict: 'The request conflicts with an existing request.',
  not_shared: 'This session is not shared.',
  host_offline: 'The session host is offline.',
  limit_reached: 'The plan of this team does not allow it.',
  rate_limited: 'Too many stored session requests.',
  unavailable: 'Stored sessions are unavailable.',
};

export class StoredWireError extends Error {
  /** `detail` is only for a refusal that Felan's API words for the user. Other errors can hold a token or internals. */
  constructor(public readonly code: StoredWireErrorCode, detail?: string) {
    super(detail || messages[code]);
    this.name = 'StoredWireError';
  }
}
