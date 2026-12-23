import type { ClientSessionSummary } from '@felan-ai/session-protocol';
import type { FelanAccount } from './account/index.js';
import type { SessionClient } from './client.js';
import type { Sessions } from './sessions.js';

type LocalDaemon = Pick<SessionClient, 'status' | 'capabilities'> & Pick<Sessions, 'request'>;

/** The ID under which this device shares its own sessions. Felan lists them too, and the daemon already has them. */
export async function sharedHostId(client: LocalDaemon): Promise<string | undefined> {
  if (client.status !== 'ready' || !client.capabilities?.operations.includes('remote.status')) return;
  try {
    const response = await client.request('remote.status', {});
    if (response.outcome === 'accepted') return response.result.host?.id.toLowerCase();
  } catch { return undefined; }
}

/** The newest sessions on the user's other devices. Empty while signed out. */
export async function otherDeviceSessions(account: Pick<FelanAccount, 'current' | 'sessionPages'>, client: LocalDaemon,
  limit: number, signal?: AbortSignal): Promise<ClientSessionSummary[]> {
  if (!await account.current()) return [];
  const pages = account.sessionPages(limit, signal);
  const [hostId, first] = await Promise.all([sharedHostId(client), pages.next()]);
  await pages.return(undefined);
  return first.done ? [] : first.value.filter(row => row.host.id.toLowerCase() !== hostId);
}
