import type { Sessions } from './sessions.js';
import { StoredConnection } from './stored-connection.js';
import { StoredSessions, type StoredSessionsOptions } from './stored-sessions.js';

/** Sessions on the user's other devices, read from Felan's stored copy with the signed-in account. */
export interface StoredSource {
  readonly sessions: Sessions;
  /** Closes the open sessions and the connection after the account changed. The source stays usable. */
  reset(): Promise<void>;
  close(): Promise<void>;
}

export function storedSource(account: ConstructorParameters<typeof StoredConnection>[0],
  { connection = new StoredConnection(account), ...options }: StoredSessionsOptions & { connection?: Pick<StoredConnection, 'connect' | 'close'> } = {}): StoredSource {
  const sessions = new StoredSessions(() => connection.connect(), options);
  return {
    sessions,
    reset: async () => { try { sessions.detachAll(); } finally { await connection.close(); } },
    close: async () => { try { sessions.close(); } finally { await connection.close(); } },
  };
}
