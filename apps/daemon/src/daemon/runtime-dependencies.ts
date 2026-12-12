import type { RuntimeDependenciesService } from '@felan-ai/agent-core';
import type { InteractionBroker } from './broker.js';
import type { HostSetup } from './host-services.js';

export function createRuntimeDependenciesPort(setup: Pick<HostSetup, 'dependency' | 'ensureDependency' | 'dependencyInstalling'>,
  broker: Pick<InteractionBroker, 'canPresent' | 'request'>): RuntimeDependenciesService {
  return Object.freeze<RuntimeDependenciesService>({
    async install(request, options) {
      const signal = options?.signal;
      if (signal?.aborted) return { status: 'cancelled', message: 'Dependency installation was cancelled.' };
      try {
        if (!validRequest(request)) return { status: 'unavailable', message: 'Unknown runtime dependency.' };
        const id = request.id;
        return await setup.ensureDependency(id, { ...(signal ? { signal } : {}), async approve(sharedSignal) {
          const dependency = setup.dependency(id);
          if (!dependency || sharedSignal?.aborted) return undefined;
          const question = { kind: 'dependency' as const, dependency: id, message: `${dependency.label}: ${dependency.description}` };
          const scope = { kind: 'host' as const };
          if (!broker.canPresent(question, scope)) return undefined;
          const answer = await broker.request(question, scope, sharedSignal ? { signal: sharedSignal } : {});
          if (answer.state !== 'answered' || answer.answer.kind !== 'dependency' || sharedSignal?.aborted) return undefined;
          return answer.answer.approved;
        } });
      } catch {
        return signal?.aborted ? { status: 'cancelled', message: 'Dependency installation was cancelled.' }
          : { status: 'unavailable', message: 'Dependency installation is unavailable.' };
      }
    },
    async installing(request) {
      try { return validRequest(request) && setup.dependencyInstalling(request.id); } catch { return false; }
    },
  });
}

function validRequest(request: { readonly id: string }): boolean {
  return !!request && typeof request.id === 'string' && request.id.length <= 128;
}
