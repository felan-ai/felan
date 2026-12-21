import { HostVoiceConnectParamsSchema, HostVoiceRouteParamsSchema, parseSchema, type Operation, type OperationParams,
  type ResponseFor } from '@felan-ai/session-protocol';
import type { VoiceBroker } from '../contracts.js';

export type VoiceRequest = <O extends Operation>(op: O, params: OperationParams<O>, options?: { session?: string; id?: string }) => Promise<ResponseFor<O>>;

export function accepted<T>(reply: { outcome: 'accepted'; result: T } | { outcome: 'rejected' | 'indeterminate'; error: { message: string } }): T {
  if (reply.outcome === 'accepted') return reply.result;
  throw new Error(reply.error.message);
}

export function createVoiceBroker(request: VoiceRequest, newRequestId: () => string): VoiceBroker {
  return {
    async connect(input, signal) {
      signal.throwIfAborted();
      const params = parseSchema(HostVoiceConnectParamsSchema, input);
      return accepted(await untilAborted(request('host.voice.connect', params, { id: newRequestId() }), signal));
    },
    async route(input, signal) {
      signal.throwIfAborted();
      const params = parseSchema(HostVoiceRouteParamsSchema, input);
      return accepted(await untilAborted(request('host.voice.route', params), signal));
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
