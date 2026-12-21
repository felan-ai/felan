import { setTimeout as sleep } from 'node:timers/promises';
import type { PublishedEvent, PublishedSession } from '@felan-ai/session-protocol';
import { PlatformClient, type SupabaseClientFactory } from '../src/remote/platform.js';
import type { ConnectorTokenSource } from '../src/remote/connector.js';
import type { BroadcastChannel } from '../src/remote/realtime.js';

const host = '019a0000-0000-7000-8000-000000000001';
const user = '019a0000-0000-7000-8000-000000000002';
export const requestLatencyMs = 5;

export function firstUploadPlatform(sample: () => void) {
  const acknowledged = new Map<string, number>();
  const messageCounts = new Map<string, number>();
  const attempts = new Set<string>();
  let requests = 0, bytes = 0, inFlight = 0, maxInFlight = 0, publishing = 0, maxPublishing = 0;
  let failed = 0, retried = 0, events = 0, firstPublicationAt = 0, lastAcknowledgedAt = 0;
  let endpoints: Record<string, number> = {};
  const token: ConnectorTokenSource = {
    token: async () => 'synthetic-benchmark-token', cachedToken: () => 'synthetic-benchmark-token',
    current: () => ({ expiresAt: Date.now() + 3_600_000, refreshAt: Date.now() + 3_000_000,
      host: { id: host, teamId: user, userId: user }, supabase: { url: 'https://benchmark.invalid', publishableKey: 'synthetic' } }),
    onChange: () => () => {}, stop() {}, invalidate() {},
  };
  const fetcher: typeof fetch = async (input, init) => {
    const url = new URL(input instanceof Request ? input.url : String(input));
    const name = url.pathname.split('/').at(-1)!;
    const body = String(init?.body ?? '');
    requests++; bytes += Buffer.byteLength(body); endpoints[name] = (endpoints[name] ?? 0) + 1;
    inFlight++; maxInFlight = Math.max(maxInFlight, inFlight);
    const publication = name === 'publish_session_events';
    if (publication) {
      firstPublicationAt ||= performance.now();
      publishing++; maxPublishing = Math.max(maxPublishing, publishing);
    }
    sample();
    try {
      await sleep(requestLatencyMs);
      let data: unknown = null;
      if (publication) {
        const args = JSON.parse(body) as { p_session: PublishedSession; p_events: PublishedEvent[] };
        const id = args.p_session.session;
        const key = `${id}:${args.p_events[0]?.seq ?? 0}:${args.p_events.at(-1)?.seq ?? 0}`;
        if (attempts.has(key)) retried++;
        attempts.add(key);
        let sequence = acknowledged.get(id) ?? 0;
        for (const event of args.p_events) {
          if (event.session !== id || event.seq !== sequence + 1) throw new Error('Noncontiguous benchmark publication');
          sequence = event.seq; events++;
          if (event.change.type === 'message.completed') messageCounts.set(id, (messageCounts.get(id) ?? 0) + 1);
        }
        acknowledged.set(id, sequence); lastAcknowledgedAt = performance.now(); data = sequence;
      } else if (name === 'claim_session_commands') data = [];
      else if (!['host_register', 'host_heartbeat'].includes(name)) throw new Error(`Unexpected benchmark RPC: ${name}`);
      return Response.json(data);
    } catch (error) {
      failed++;
      throw error;
    } finally {
      inFlight--; if (publication) publishing--;
      sample();
    }
  };
  const factory: SupabaseClientFactory = (_url, _key, options) => {
    const transport = options.global!.fetch!;
    return {
      rpc: async (name, params) => {
        const response = await transport(`https://benchmark.invalid/rest/v1/rpc/${name}`, {
          method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(params ?? {}),
        });
        const data: unknown = await response.json();
        return { data: response.ok ? data : null, error: response.ok ? null : data, status: response.status };
      },
      realtime: { setAuth: async () => {} },
      channel: () => {
        const channel: BroadcastChannel = {
          on: () => channel,
          subscribe: listener => { queueMicrotask(() => listener('SUBSCRIBED')); return channel; },
          send: async () => {}, unsubscribe: async () => {},
        };
        return channel;
      },
    };
  };
  return {
    token, acknowledged, messageCounts,
    connect: (source: ConnectorTokenSource) => PlatformClient.connect(source, { clientFactory: factory, fetch: fetcher }),
    stats: () => ({ requests, bytes, inFlight, maxInFlight, maxPublishing, failed, retried, events, firstPublicationAt, lastAcknowledgedAt, endpoints }),
    reset() {
      if (inFlight) throw new Error('Cannot reset an active benchmark platform');
      requests = bytes = maxInFlight = maxPublishing = failed = retried = events = firstPublicationAt = lastAcknowledgedAt = 0;
      endpoints = {}; acknowledged.clear(); messageCounts.clear(); attempts.clear();
    },
  };
}
