import type { VoiceDaemonClient } from '@felan-ai/voice-app/bootstrap';
import { sameAccount, type AccountIdentity } from '../client/account/api.js';
import type { FelanAccount } from '../client/account/index.js';
import type { SessionClient } from '../client/client.js';
import { otherDeviceSessions } from '../client/other-devices.js';
import { RoutedSessions } from '../client/routed-sessions.js';
import type { StoredSource } from '../client/stored-source.js';

// Voice reads this list on a timer. Sessions that are running are the most recent ones, so one short page has them.
const LISTED_SESSIONS = 50;

/** Gives voice the routing the TUI has: the daemon for a session on this device, Felan's stored copy for any other. */
export function voiceSessionClient(client: SessionClient, account: Pick<FelanAccount, 'current' | 'sessionPages'>,
  stored: StoredSource): VoiceDaemonClient {
  const routed = new RoutedSessions(client, stored.sessions, () => client.status === 'ready');
  const closing = new AbortController();
  let identity: AccountIdentity | undefined;
  let listedForEarlierAccount = false;
  /** The user signs in and out in the TUI while voice runs. Sessions that another account opened must not stay open. */
  const signedIn = async (): Promise<boolean> => {
    const current = await account.current();
    if (identity && !sameAccount(identity, current)) {
      listedForEarlierAccount = true;
      await stored.reset();
    }
    identity = current;
    return current !== undefined;
  };
  return {
    connect: () => client.connect(),
    close() {
      closing.abort();
      try { client.close(); }
      finally { void stored.close().catch(() => { /* The process is ending, and the connection may already be gone. */ }); }
    },
    get status() { return client.status; },
    get reconnection() { return client.reconnection; },
    get capabilities() { return client.capabilities; },
    // The voice kind and prompt context came with the same daemon, so a daemon that takes one keeps the other.
    keepsPromptContext: () => client.kind === 'voice',
    subscribe: listener => client.subscribe(listener),
    request: (op, params, target) => routed.request(op, params, target),
    // Without a sign-in there is no other device to look on, and the daemon's own answer for an unknown session stands.
    attach: async session => await signedIn() ? routed.attach(session) : client.attach(session),
    detach: session => routed.detach(session),
    readAttachment: session => routed.readAttachment(session),
    async otherDeviceSessions() {
      await signedIn();
      try {
        // A list request in flight would keep the process alive after voice stops.
        const sessions = await otherDeviceSessions(account, client, LISTED_SESSIONS, closing.signal);
        listedForEarlierAccount = false;
        return sessions;
      } catch (error) {
        // Voice keeps its last list when a read fails. That list must not be the one of an account that has gone.
        if (!listedForEarlierAccount) throw error;
        listedForEarlierAccount = false;
        return [];
      }
    },
  };
}
