import type { AgentRuntime, ExtensionConfigDefinition, ExtensionConfigOverride, ModelRuntime, RuntimeDependencyInstallResult } from '@felan-ai/agent-core';
import type { HostSubscriptions as HostSubscriptionsResult, HostVoiceConnectParams, HostVoiceConnectResult, HostVoiceModelsResult, HostVoiceRouteParams, HostVoiceRouteResult, JsonValue, OperationParams, OperationResult, SetupCatalog, SetupJob, SetupStart, SetupStatus } from '@felan-ai/session-protocol';
import type { InteractionBroker } from './broker.js';

export interface HostConfiguration {
  get(scope: OperationParams<'config.get'>['scope'], model?: { provider: string; id: string }): Promise<OperationResult<'config.get'>>;
  set(scope: OperationParams<'config.set'>['scope'], input: unknown): Promise<void>;
  prepare(scope: OperationParams<'config.set'>['scope'], input: unknown): void;
  sessionOverrides(input: unknown, previous?: readonly ExtensionConfigOverride[]): { extensionId: string; source: string; values: Record<string, JsonValue> }[];
  sessionValues(overrides: readonly ExtensionConfigOverride[]): Promise<OperationResult<'config.get'>>;
}

export interface HostSetup {
  dependency(id: string): { readonly label: string; readonly description: string } | undefined;
  /** `approve` answers a policy that requires consent; it resolves undefined when nobody could be asked, which is not a refusal. */
  ensureDependency(id: string, options?: { readonly signal?: AbortSignal; approve?(signal?: AbortSignal): Promise<boolean | undefined> }): Promise<RuntimeDependencyInstallResult>;
  dependencyInstalling(id: string): boolean;
  startDependencyInstalls(): void;
  catalog(): Promise<SetupCatalog>;
  status(): Promise<SetupStatus>;
  modelProviderReady?(): Promise<boolean>;
  validateStart(value: SetupStart): void;
  start(request: SetupStart, client: string): SetupJob;
  read(id: string, client: string): SetupJob;
  answer(id: string, promptId: string, text: string, client: string): Promise<void>;
  cancel(id: string, client: string): void;
  prepareOpenLink(id: string, index: number, client: string): () => Promise<void>;
  disconnected(client: string): void;
  beginDrain(): void;
  /** Accepts new jobs again after an abandoned drain. */
  endDrain?(): void;
  drain(): Promise<void>;
}

/** Plan usage of the host's signed-in subscriptions, served as `host.subscriptions`. */
export interface HostSubscriptions {
  /** Answers from a shared, rate-limited cache; providers that are not signed in are omitted. */
  read(): Promise<HostSubscriptionsResult>;
}

/** One model reply outside any session, served as `host.model.invoke`. Failures can be shown to clients: never include upstream response bodies, headers, or credentials in error messages. */
export interface HostModel {
  invoke(params: OperationParams<'host.model.invoke'>, signal?: AbortSignal): Promise<OperationResult<'host.model.invoke'>>;
}

/** Failures can be shown to clients: never include upstream response bodies, headers, or credentials in error messages. */
export interface HostVoice {
  models(signal?: AbortSignal): Promise<HostVoiceModelsResult>;
  connect(params: HostVoiceConnectParams, signal?: AbortSignal): Promise<HostVoiceConnectResult>;
  route(params: HostVoiceRouteParams, signal?: AbortSignal): Promise<HostVoiceRouteResult>;
}

export interface HostServices {
  readonly configuration: HostConfiguration;
  readonly setup: HostSetup;
  readonly subscriptions?: HostSubscriptions;
  readonly voice?: HostVoice;
  readonly model?: HostModel;
  prepareRoot?(request: { cwd: string; extensions?: readonly string[] }, caller: {
    recipient?: string; signal: AbortSignal;
  }): Promise<{ cwd: string; extensionPaths: readonly string[] }>;
}

export interface HostServicesRequest {
  readonly dependencyInstalls: 'allow' | 'ask' | 'deny';
  readonly agentDir: string;
  readonly homeDir: string;
  readonly runtime: AgentRuntime;
  readonly models: ModelRuntime;
  readonly definitions: readonly ExtensionConfigDefinition[];
  readonly interactions: Pick<InteractionBroker, 'request'>;
  refreshModelAvailability(signal: AbortSignal): Promise<void>;
  assertCurrent(): void;
}

