import { describe, expect, it, vi } from 'vitest';
import type { HostSetup } from '../src/daemon/host-services.js';
import { createRuntimeDependenciesPort } from '../src/daemon/runtime-dependencies.js';

function fixture(available = true) {
  const sharedSignal = new AbortController().signal;
  const setup = {
    dependency: vi.fn<HostSetup['dependency']>(() => ({ label: 'Trusted dependency', description: 'Install the reviewed package.' })),
    ensureDependency: vi.fn<HostSetup['ensureDependency']>(async (_id, options) => {
      const answer = await options?.approve?.(sharedSignal);
      return answer ? { status: 'installed' } : answer === undefined
        ? { status: 'unavailable', message: 'Dependency installation requires a local console.' }
        : { status: 'cancelled', message: 'Dependency installation was not approved.' };
    }),
    dependencyInstalling: vi.fn(() => true),
  };
  const broker = {
    canPresent: vi.fn(() => available),
    request: vi.fn(async () => ({ state: 'answered' as const, answer: { kind: 'dependency' as const, approved: true } })),
  };
  return { setup, broker, port: createRuntimeDependenciesPort(setup, broker), sharedSignal };
}

describe('runtime dependency kernel port', () => {
  it('supplies a host-scoped local-console approval callback to the setup manager', async () => {
    const { setup, broker, port, sharedSignal } = fixture();
    const { signal } = new AbortController();
    expect(await port.install({ id: 'markitdown' }, { signal })).toEqual({ status: 'installed' });
    expect(setup.ensureDependency).toHaveBeenCalledWith('markitdown', { signal, approve: expect.any(Function) });
    expect(broker.canPresent).toHaveBeenCalledWith(expect.objectContaining({ kind: 'dependency', dependency: 'markitdown' }), { kind: 'host' });
    expect(broker.request).toHaveBeenCalledWith(expect.objectContaining({ kind: 'dependency' }), { kind: 'host' }, { signal: sharedSignal });
  });

  it('does not ask for approval if host setup does not require it', async () => {
    const { setup, broker, port } = fixture();
    setup.ensureDependency.mockResolvedValueOnce({ status: 'installed' });
    await expect(port.install({ id: 'rtk' })).resolves.toEqual({ status: 'installed' });
    expect(broker.canPresent).not.toHaveBeenCalled(); expect(broker.request).not.toHaveBeenCalled();
  });

  it('reports that nobody could be asked, without making a request, when no local console is eligible', async () => {
    const { setup, broker, port } = fixture(false);
    expect(await port.install({ id: 'rtk' })).toEqual({ status: 'unavailable', message: 'Dependency installation requires a local console.' });
    expect(broker.request).not.toHaveBeenCalled(); expect(setup.ensureDependency).toHaveBeenCalledOnce();
  });

  it('does not treat an unanswered question as a refusal', async () => {
    const { broker, port } = fixture();
    broker.request.mockResolvedValueOnce({ state: 'expired' } as never);
    expect(await port.install({ id: 'rtk' })).toEqual({ status: 'unavailable', message: 'Dependency installation requires a local console.' });
  });

  it('handles a refusal and a preflight caller cancellation', async () => {
    const { setup, broker, port } = fixture();
    broker.request.mockResolvedValueOnce({ state: 'answered', answer: { kind: 'dependency', approved: false } });
    expect((await port.install({ id: 'rtk' })).status).toBe('cancelled');
    const controller = new AbortController(); controller.abort();
    expect((await port.install({ id: 'rtk' }, { signal: controller.signal })).status).toBe('cancelled');
    expect(broker.request).toHaveBeenCalledTimes(1); expect(setup.ensureDependency).toHaveBeenCalledTimes(1);
  });

  it('does not dispatch invalid requests or disclose backend exceptions', async () => {
    const { setup, broker, port } = fixture();
    expect(await port.install({ id: 'x'.repeat(129) })).toMatchObject({ status: 'unavailable' });
    expect(setup.ensureDependency).not.toHaveBeenCalled();
    setup.ensureDependency.mockRejectedValueOnce(new Error('private backend sentinel'));
    const result = await port.install({ id: 'unknown' });
    expect(result.status).toBe('unavailable');
    expect(JSON.stringify(result)).not.toContain('private backend sentinel');
    expect(broker.request).not.toHaveBeenCalled();
  });

  it('forwards valid installing requests through its frozen, exception-safe port', async () => {
    const { setup, port } = fixture();
    expect(Object.isFrozen(port)).toBe(true);
    await expect(port.installing!({ id: 'rtk' })).resolves.toBe(true);
    expect(setup.dependencyInstalling).toHaveBeenCalledExactlyOnceWith('rtk');
    await expect(port.installing!({ id: 'x'.repeat(129) })).resolves.toBe(false);
    expect(setup.dependencyInstalling).toHaveBeenCalledOnce();
    setup.dependencyInstalling.mockImplementationOnce(() => { throw new Error('private backend sentinel'); });
    await expect(port.installing!({ id: 'rtk' })).resolves.toBe(false);
  });
});
