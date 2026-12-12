import { defineServiceContract } from '../services.js';

export type RuntimeDependencyInstallResult =
  | { readonly status: 'installed' }
  | { readonly status: 'cancelled' | 'unavailable'; readonly message: string };

/**
 * `install` asks the host to make a dependency ready. Host policy decides whether
 * to install automatically, after a local-console answer, or not at all.
 */
export interface RuntimeDependenciesService {
  install(request: { readonly id: string }, options?: { readonly signal?: AbortSignal }): Promise<RuntimeDependencyInstallResult>;
  /** True while the host is installing this dependency, regardless of who asked, so consumers can defer missing-dependency notices. */
  installing?(request: { readonly id: string }): Promise<boolean>;
}

export const RUNTIME_DEPENDENCIES_SERVICE = defineServiceContract<RuntimeDependenciesService>('felan.runtime.dependencies', 1);
