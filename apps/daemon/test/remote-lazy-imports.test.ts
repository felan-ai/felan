import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { PlatformClient, RemoteSupabaseClient, SupabaseClientFactory } from '../src/remote/platform.js';
import type { HostTokenInfo, HostTokenProvider } from '../src/remote/token.js';

const platforms: PlatformClient[] = [];
beforeEach(() => { vi.resetModules(); });
afterEach(async () => {
  await Promise.all(platforms.splice(0).map(platform => platform.close()));
  vi.doUnmock('@supabase/supabase-js');
  vi.resetModules();
});

function setup() {
  const id = '019a0000-0000-7000-8000-000000000001';
  const info: HostTokenInfo = { refreshAt: 10_000, expiresAt: 20_000, host: { id, teamId: id, userId: id },
    supabase: { url: 'https://db.example.test', publishableKey: 'public' } };
  const source: HostTokenProvider = {
    token: vi.fn(async () => 'host-token'), cachedToken: () => 'host-token', current: () => info, onChange: () => () => {},
  };
  const client: RemoteSupabaseClient = {
    rpc: vi.fn<RemoteSupabaseClient['rpc']>().mockResolvedValue({ data: null, error: null }),
    realtime: { setAuth: vi.fn(async () => {}) }, channel: vi.fn(() => { throw new Error('unused'); }),
  };
  const factory = vi.fn<SupabaseClientFactory>(() => client);
  return { source, client, factory };
}

describe('remote Supabase loading', () => {
  it('does not load Supabase on connector import and shares one load across platform connections', async () => {
    const f = setup(); const loaded = vi.fn();
    vi.doMock('@supabase/supabase-js', async importOriginal => {
      loaded();
      return { ...await importOriginal<typeof import('@supabase/supabase-js')>(), createClient: f.factory };
    });

    const { RemoteConnector } = await import('../src/remote/connector.js');
    expect(RemoteConnector).toBeTypeOf('function');
    expect(loaded).not.toHaveBeenCalled();
    const { PlatformClient } = await import('../src/remote/platform.js');
    expect(loaded).not.toHaveBeenCalled();

    platforms.push(...await Promise.all([PlatformClient.connect(f.source), PlatformClient.connect(f.source)]));
    expect(loaded).toHaveBeenCalledTimes(1);
    expect(f.factory).toHaveBeenCalledTimes(2);
    expect(f.client.realtime.setAuth).toHaveBeenNthCalledWith(1, 'host-token');
    expect(f.client.realtime.setAuth).toHaveBeenNthCalledWith(2, 'host-token');
    await platforms[0]!.heartbeat();
    expect(f.client.rpc).toHaveBeenCalledWith('host_heartbeat', undefined);

    platforms.push(await PlatformClient.connect(f.source));
    expect(loaded).toHaveBeenCalledTimes(1);
    expect(f.factory).toHaveBeenCalledTimes(3);
  });

  it('does not load Supabase for an injected client or a failed token exchange', async () => {
    const f = setup(); const loaded = vi.fn();
    vi.doMock('@supabase/supabase-js', async importOriginal => {
      loaded();
      return importOriginal<typeof import('@supabase/supabase-js')>();
    });
    const { PlatformClient } = await import('../src/remote/platform.js');

    platforms.push(await PlatformClient.connect(f.source, { clientFactory: f.factory }));
    expect(f.factory).toHaveBeenCalledTimes(1);
    const failure = new Error('token exchange failed');
    vi.mocked(f.source.token).mockRejectedValueOnce(failure);
    await expect(PlatformClient.connect(f.source)).rejects.toBe(failure);
    expect(loaded).not.toHaveBeenCalled();
  });

  it('reports a failed import as retryable without exposing its error and retries the next connection', async () => {
    const f = setup(); const loaded = vi.fn();
    vi.doMock('@supabase/supabase-js', async importOriginal => {
      loaded();
      const original = await importOriginal<typeof import('@supabase/supabase-js')>();
      if (loaded.mock.calls.length === 1) throw new Error('Cannot load client: fln_pat_fixture_secret');
      return { ...original, createClient: f.factory };
    });
    const { PlatformClient } = await import('../src/remote/platform.js');

    await expect(PlatformClient.connect(f.source)).rejects.toMatchObject({
      name: 'PlatformError', kind: 'retry', message: 'Platform is temporarily unavailable.',
    });
    expect(loaded).toHaveBeenCalledTimes(1);
    expect(f.factory).not.toHaveBeenCalled();

    platforms.push(await PlatformClient.connect(f.source));
    expect(loaded).toHaveBeenCalledTimes(2);
    expect(f.factory).toHaveBeenCalledTimes(1);
    expect(f.client.realtime.setAuth).toHaveBeenCalledWith('host-token');
  });
});
