import { HostVoiceConnectParamsSchema, HostVoiceRouteParamsSchema, parseSchema } from '@felan-ai/session-protocol';
import { accepted } from '../acp/daemon-session.js';
import { newRequestId, type SessionClient } from '../client/client.js';
import type { VoiceBroker } from './contracts.js';

export function createVoiceBroker(client: Pick<SessionClient, 'request'>): VoiceBroker {
  return {
    async connect(request, signal) {
      signal.throwIfAborted();
      const params = parseSchema(HostVoiceConnectParamsSchema, request);
      return accepted(await untilAborted(client.request('host.voice.connect', params, { id: newRequestId() }), signal));
    },
    async route(request, signal) {
      signal.throwIfAborted();
      const params = parseSchema(HostVoiceRouteParamsSchema, request);
      return accepted(await untilAborted(client.request('host.voice.route', params), signal));
    },
  };
}

async function untilAborted<T>(pending: Promise<T>, signal: AbortSignal): Promise<T> {
  let abort!: () => void;
  const interrupted = new Promise<never>((_, reject) => {
    abort = () => reject(signal.reason);
    signal.addEventListener('abort', abort, { once: true });
  });
  try {
    if (signal.aborted) abort();
    return await Promise.race([pending, interrupted]);
  } finally {
    signal.removeEventListener('abort', abort);
  }
}
