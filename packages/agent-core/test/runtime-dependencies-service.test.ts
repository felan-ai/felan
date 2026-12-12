import { describe, expect, it, vi } from 'vitest';
import { RUNTIME_DEPENDENCIES_SERVICE, createExtensionServiceAccess, createFelanServiceRegistry } from '../src/index.js';

describe('host-owned runtime dependency operations', () => {
  it('exposes an optional named operation without callback, command or download authority', async () => {
    const registry = createFelanServiceRegistry();
    const access = createExtensionServiceAccess(registry, { optional: [RUNTIME_DEPENDENCIES_SERVICE] });
    expect(access.get(RUNTIME_DEPENDENCIES_SERVICE)).toBeUndefined();
    const install = vi.fn(async () => ({ status: 'installed' as const }));
    registry.set(RUNTIME_DEPENDENCIES_SERVICE, { install });
    expect(access.get(RUNTIME_DEPENDENCIES_SERVICE)!.installing).toBeUndefined();
    const signal = new AbortController().signal;
    await expect(access.get(RUNTIME_DEPENDENCIES_SERVICE)!.install({ id: 'fixture' }, { signal })).resolves.toEqual({ status: 'installed' });
    expect(install).toHaveBeenCalledExactlyOnceWith({ id: 'fixture' }, { signal });
    expect(RUNTIME_DEPENDENCIES_SERVICE.key).toBe('felan.runtime.dependencies@1');
    registry.revoke();
    expect(() => access.get(RUNTIME_DEPENDENCIES_SERVICE)).toThrow('revoked');
  });

  it('exposes installation status when the host provides it', async () => {
    const registry = createFelanServiceRegistry();
    const access = createExtensionServiceAccess(registry, { optional: [RUNTIME_DEPENDENCIES_SERVICE] });
    const installing = vi.fn(async () => true);
    registry.set(RUNTIME_DEPENDENCIES_SERVICE, { install: async () => ({ status: 'installed' }), installing });
    await expect(access.get(RUNTIME_DEPENDENCIES_SERVICE)!.installing?.({ id: 'fixture' })).resolves.toBe(true);
    expect(installing).toHaveBeenCalledExactlyOnceWith({ id: 'fixture' });
  });
});
