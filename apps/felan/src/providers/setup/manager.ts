import { randomUUID } from 'node:crypto';
import { stripVTControlCharacters } from 'node:util';
import type { AgentRuntime, ModelRuntime, RuntimeDependencyInstallResult } from '@felan-ai/agent-core';
import { SetupCatalogSchema, SetupJobSchema, SetupStartSchema, SetupStatusSchema, parseSchema, type SetupCatalog, type SetupJob, type SetupStart, type SetupStatus } from '@felan-ai/session-protocol';
import { isBuiltinExtensionEnabled, mergeDaemonGlobalSettings, readDaemonGlobalSettings, updateDaemonGlobalSettings, type DaemonGlobalSettings } from '../global-settings.js';
import { FELAN_DEFAULT_MODEL_PER_PROVIDER } from '../model-defaults.js';
import { AuthCleanupError, startAuthWorker } from './auth-driver.js';
import type { HostServicesRequest, HostSetup, SetupDependency } from '@felan-ai/daemon/session-runtime';
import { commandError, redact } from '@felan-ai/daemon/provider';

interface Job {
  client: string;
  view: SetupJob;
  control: AbortController;
  work: Promise<void>;
  answer?: (id: string, text: string) => Promise<void>;
  committed?: boolean;
}

export interface SetupManagerOptions {
  agentDir: string;
  runtime: AgentRuntime;
  models: Pick<ModelRuntime, 'getProviders' | 'getProviderAuthStatus' | 'getAvailableSnapshot' | 'isUsingOAuth' | 'listCredentials' | 'logout'>;
  assertCurrent(): void;
  dependencyInstalls: HostServicesRequest['dependencyInstalls'];
  startupSettings?: DaemonGlobalSettings;
  dependencies?: readonly SetupDependency[];
  /** Session model providers with nothing to install. They count for model readiness and have no dependency row. */
  modelProviders?: readonly Pick<SetupDependency, 'extension' | 'check'>[];
  login?: typeof startAuthWorker;
  refreshModels?(provider: string, signal: AbortSignal): Promise<void>;
  open(value: string, signal: AbortSignal): Promise<void>;
}

type EnsureOptions = NonNullable<Parameters<HostSetup['ensureDependency']>[1]>;
type DependencyFailure = Exclude<RuntimeDependencyInstallResult, { status: 'installed' }>;
interface DependencyInstall {
  control: AbortController;
  explicit: AbortController;
  progress: Set<(message: string) => void>;
  work: Promise<RuntimeDependencyInstallResult>;
}

const cancelled: DependencyFailure = Object.freeze({ status: 'cancelled', message: 'Dependency installation was cancelled.' });

export class HostSetupManager implements HostSetup {
  private readonly jobs = new Map<string, Job>();
  private readonly dependencies: readonly SetupDependency[];
  private readonly dependencyInstalls = new Map<string, DependencyInstall>();
  private readonly dependencyFailures = new Map<string, DependencyFailure>();
  private closed = false;
  private failure: unknown;

  constructor(private readonly options: SetupManagerOptions) { this.dependencies = options.dependencies ?? []; }

  dependency(id: string): { readonly label: string; readonly description: string } | undefined {
    this.check();
    const value = this.dependencies.find(dependency => dependency.id === id && dependency.install);
    return value ? { label: value.label, description: value.description } : undefined;
  }

  ensureDependency(id: string, options?: EnsureOptions): Promise<RuntimeDependencyInstallResult> {
    return this.requestDependency(id, options);
  }

  dependencyInstalling(id: string): boolean { return this.dependencyInstalls.has(id); }

  startDependencyInstalls(): void {
    if (this.options.dependencyInstalls !== 'allow') return;
    for (const dependency of this.dependencies) {
      if (dependency.timing === 'start' && isBuiltinExtensionEnabled(this.options.startupSettings ?? {}, dependency.extension)) {
        void this.ensureDependency(dependency.id).catch(() => {});
      }
    }
  }

  private async requestDependency(id: string, options: EnsureOptions & {
    explicit?: boolean; progress?(message: string): void;
  } = {}): Promise<RuntimeDependencyInstallResult> {
    if (options.signal?.aborted) return cancelled;
    this.check();
    const dependency = this.dependencies.find(dependency => dependency.id === id);
    if (!dependency) return { status: 'unavailable', message: 'Unknown runtime dependency.' };
    if (options.explicit) this.dependencyFailures.delete(id);
    let active = this.dependencyInstalls.get(id);
    if (!active) {
      const control = new AbortController(), explicit = new AbortController(), progress = new Set<(message: string) => void>();
      const work = Promise.resolve().then(() => this.runDependency(dependency, control.signal, explicit.signal, options.approve,
        value => { for (const report of progress) report(value); }));
      active = { control, explicit, progress, work };
      this.dependencyInstalls.set(id, active);
    }
    if (options.explicit) active.explicit.abort();
    if (options.progress) active.progress.add(options.progress);
    try { return await waitForResult(active.work, options.signal, cancelled); }
    finally { if (options.progress) active.progress.delete(options.progress); }
  }

  private async runDependency(dependency: SetupDependency, signal: AbortSignal, explicit: AbortSignal,
    approve: EnsureOptions['approve'], progress: (message: string) => void): Promise<RuntimeDependencyInstallResult> {
    const policy = this.options.dependencyInstalls;
    const remember = (result: DependencyFailure) => { signal.throwIfAborted(); this.dependencyFailures.set(dependency.id, Object.freeze(result)); return result; };
    try {
      signal.throwIfAborted();
      const runtime = cancellableRuntime(this.options.runtime, signal);
      const settings = await readDaemonGlobalSettings(this.options.agentDir, this.options.assertCurrent);
      signal.throwIfAborted();
      if (!isBuiltinExtensionEnabled(settings, dependency.extension)) return { status: 'unavailable', message: 'The extension is disabled.' };
      const current = await Promise.resolve().then(() => dependency.check(runtime)).catch(() => ({ available: false }));
      signal.throwIfAborted();
      if (current.available) return { status: 'installed' };
      if (!dependency.install) return { status: 'unavailable', message: 'No managed installer is available for this dependency.' };
      if (policy === 'deny') return { status: 'unavailable', message: 'Host policy denies dependency installation.' };
      const failure = this.dependencyFailures.get(dependency.id);
      if (failure) return failure;
      if (policy === 'ask' && !explicit.aborted) {
        const approvalSignal = AbortSignal.any([signal, explicit]);
        const answer = approve ? await waitForResult(Promise.resolve().then(() => approve(approvalSignal)).catch(() => undefined), approvalSignal, undefined) : undefined;
        signal.throwIfAborted();
        if (!explicit.aborted) {
          if (answer === undefined) return { status: 'unavailable', message: 'Dependency installation requires a local console.' };
          if (!answer) return remember({ status: 'cancelled', message: 'Dependency installation was not approved.' });
        }
        const latest = await readDaemonGlobalSettings(this.options.agentDir, this.options.assertCurrent);
        signal.throwIfAborted();
        if (!isBuiltinExtensionEnabled(latest, dependency.extension)) return { status: 'unavailable', message: 'The extension is disabled.' };
      }
      this.options.assertCurrent();
      try {
        const result = await dependency.install(runtime, progress);
        signal.throwIfAborted();
        const status = await dependency.check(runtime);
        signal.throwIfAborted();
        if (status.available) return { status: 'installed' };
        return remember({ status: 'unavailable', message: dependencyMessage(installFailureReason(result) ?? status.reason ?? 'The installed dependency is unavailable.') });
      } catch (error) {
        return remember({ status: 'unavailable', message: dependencyMessage(error instanceof Error ? error.message : String(error)) });
      }
    } catch {
      return signal.aborted ? cancelled : { status: 'unavailable', message: 'Local dependency setup is unavailable.' };
    } finally { this.dependencyInstalls.delete(dependency.id); }
  }

  async catalog(): Promise<SetupCatalog> {
    const { providers, credentials, dependencies } = await this.status();
    return parseSchema(SetupCatalogSchema, { providers, credentials,
      dependencies: dependencies.map(({ purpose, timing, source, installing, failure, ...row }) => row) });
  }

  async status(): Promise<SetupStatus> {
    this.check();
    const settings = await readDaemonGlobalSettings(this.options.agentDir, this.options.assertCurrent);
    const providers = this.options.models.getProviders().flatMap(provider => {
      const methods: Array<'oauth' | 'api_key'> = [];
      if (provider.auth.oauth) methods.push('oauth');
      if (provider.auth.apiKey) methods.push('api_key');
      const status = this.options.models.getProviderAuthStatus(provider.id);
      return methods.length ? [{ id: provider.id, label: clean(provider.name || provider.id), configured: status.configured, methods,
        subscription: provider.auth.oauth?.isSubscription === true, apiKeyLogin: !!provider.auth.apiKey?.login,
        ...(provider.auth.apiKey ? { apiKeyName: clean(provider.auth.apiKey.name) } : {}),
        ...(status.configured ? { status: { type: this.options.models.isUsingOAuth(provider.id) ? 'oauth' as const : 'api_key' as const,
          ...((status.label ?? status.source) ? { source: clean((status.label ?? status.source)!) } : {}) } } : {}),
        ...(provider.auth.oauth?.loginLabel ? { oauthLabel: clean(provider.auth.oauth.loginLabel) } : {}) }] : [];
    }).sort((a, b) => a.label.localeCompare(b.label));
    const credentials = (await this.options.models.listCredentials({ signal: AbortSignal.timeout(15_000) })).map(({ providerId, type }) => {
      const provider = this.options.models.getProviders().find(value => value.id === providerId);
      return { id: providerId, label: clean(provider?.name ?? providerId), type, subscription: provider?.auth.oauth?.isSubscription === true };
    }).sort((a, b) => a.label.localeCompare(b.label));
    const dependencies = await Promise.all(this.dependencies.map(async dependency => {
      let status: Awaited<ReturnType<SetupDependency['check']>>;
      try { status = await dependency.check(this.options.runtime); }
      catch { status = { available: false, reason: 'Dependency detection failed; inspect the local installation before retrying.' }; }
      const enabled = isBuiltinExtensionEnabled(settings, dependency.extension);
      const failure = this.dependencyFailures.get(dependency.id);
      return { id: dependency.id, label: dependency.label, description: dependency.description, purpose: dependency.purpose,
        enabled, available: status.available, installable: enabled && !!dependency.install && this.options.dependencyInstalls !== 'deny',
        needsSetup: false, installing: this.dependencyInstalling(dependency.id),
        ...(dependency.timing === undefined ? {} : { timing: dependency.timing }),
        ...(status.source === undefined ? {} : { source: status.source }),
        ...(failure === undefined ? {} : { failure: failure.message }),
        ...(status.version === undefined ? {} : { version: dependencyText(status.version, 128) }),
        ...(status.reason === undefined ? {} : { reason: dependencyText(status.reason, 4096) }) };
    }));
    this.check(); return parseSchema(SetupStatusSchema, { providers, credentials, dependencies, dependencyInstalls: this.options.dependencyInstalls });
  }

  async modelProviderReady(): Promise<boolean> {
    this.check();
    const candidates = [...this.dependencies.filter(dependency => dependency.providesModels), ...(this.options.modelProviders ?? [])];
    if (!candidates.length) return false;
    const settings = await readDaemonGlobalSettings(this.options.agentDir, this.options.assertCurrent);
    for (const dependency of candidates) {
      if (!isBuiltinExtensionEnabled(settings, dependency.extension)) continue;
      if (await dependency.check(this.options.runtime).then(status => status.available, () => false)) return true;
    }
    return false;
  }

  validateStart(value: SetupStart): void {
    this.check(); const request = parseSchema(SetupStartSchema, value);
    if ([...this.jobs.values()].filter(job => !terminal(job.view)).length >= 8) throw commandError('request_capacity');
    if (request.kind !== 'dependencies') {
      const provider = this.options.models.getProviders().find(provider => provider.id === request.provider);
      if (request.kind === 'login' && (!provider || !(request.method === 'oauth' ? provider.auth.oauth : provider.auth.apiKey?.login))) throw commandError('unavailable');
      if ([...this.jobs.values()].some(job => !terminal(job.view) && job.view.kind !== 'dependencies')) throw commandError('busy');
    } else {
      if (new Set(request.choices.map(choice => choice.id)).size !== request.choices.length) throw commandError('invalid_request');
      if (request.choices.some(choice => !this.dependencies.some(dependency => dependency.id === choice.id
        && (choice.action !== 'install' || dependency.install)))) throw commandError('invalid_request');
      if ([...this.jobs.values()].some(job => !terminal(job.view) && job.view.kind === 'dependencies')) throw commandError('busy');
    }
  }

  start(request: SetupStart, client: string): SetupJob {
    this.validateStart(request);
    const job: Job = { client, control: new AbortController(), work: Promise.resolve(), view: {
      id: randomUUID(), kind: request.kind, state: 'running', message: request.kind === 'login' ? 'Starting provider sign-in…' : request.kind === 'logout' ? 'Removing stored credentials…' : 'Preparing dependencies…',
    } };
    this.jobs.set(job.view.id, job);
    job.work = Promise.resolve().then(async () => {
      const message = request.kind === 'login' ? await this.login(job, request) : request.kind === 'logout' ? await this.logout(job, request.provider) : await this.install(job, request);
      if (!job.committed) job.control.signal.throwIfAborted(); this.options.assertCurrent();
      job.view = { id: job.view.id, kind: job.view.kind, state: 'completed', message: message ?? (request.kind === 'login' ? 'Authentication saved.' : 'Dependencies updated. New sessions or an explicit reload pick up changes.') };
    }).catch(error => {
      if (error instanceof AuthCleanupError) this.failure = error;
      job.view = { id: job.view.id, kind: job.view.kind, state: job.control.signal.aborted ? 'cancelled' : 'failed',
        message: job.control.signal.aborted ? 'Setup cancelled.' : error instanceof DependencySetupError ? error.message : 'Setup failed. No automatic retry was attempted.' };
    }).finally(() => {
      delete job.answer;
      for (const [id, older] of this.jobs) {
        if (this.jobs.size <= 32) break;
        if (terminal(older.view)) this.jobs.delete(id);
      }
    });
    return this.read(job.view.id, client);
  }

  read(id: string, client: string): SetupJob { return parseSchema(SetupJobSchema, structuredClone(this.owned(id, client).view)); }

  async answer(id: string, promptId: string, text: string, client: string): Promise<void> {
    this.check(); const job = this.owned(id, client);
    if (job.view.state !== 'waiting' || job.view.prompt?.id !== promptId || !job.answer) throw commandError('already_resolved');
    if (job.view.prompt.kind === 'select' && !job.view.prompt.choices.some(choice => choice.id === text)) throw commandError('invalid_request');
    delete job.view.prompt; job.view.state = 'running';
    await job.answer(promptId, text);
  }

  cancel(id: string, client: string): void {
    this.abort(this.owned(id, client));
  }

  prepareOpenLink(id: string, index: number, client: string): () => Promise<void> {
    this.check(); const job = this.owned(id, client); const link = job.view.links?.[index];
    if (!link || terminal(job.view)) throw commandError('not_found');
    return () => this.options.open(link.url, job.control.signal);
  }

  disconnected(client: string): void { for (const job of this.jobs.values()) if (job.client === client) this.abort(job); }
  beginDrain(): void {
    this.closed = true;
    for (const job of this.jobs.values()) this.abort(job);
    for (const install of this.dependencyInstalls.values()) install.control.abort();
  }
  endDrain(): void { this.closed = false; }
  async drain(): Promise<void> {
    this.beginDrain();
    await Promise.all([...Array.from(this.jobs.values(), job => job.work), ...Array.from(this.dependencyInstalls.values(), install => install.work)]);
    if (this.failure) throw this.failure;
  }

  private check(): void { this.options.assertCurrent(); if (this.closed || this.failure) throw commandError('unavailable'); }
  private abort(job: Job): void { if (!terminal(job.view)) { job.view.state = 'cancelling'; delete job.view.prompt; job.control.abort(); } }
  private owned(id: string, client: string): Job {
    this.options.assertCurrent(); const job = this.jobs.get(id);
    if (!job || job.client !== client) throw commandError('forbidden'); return job;
  }

  private async login(job: Job, request: Extract<SetupStart, { kind: 'login' }>): Promise<string | undefined> {
    const driver = await (this.options.login ?? startAuthWorker)(this.options.runtime, {
      kind: 'start', agentDir: this.options.agentDir, provider: request.provider, method: request.method,
    }, { signal: job.control.signal, event: event => {
      if (job.control.signal.aborted) return;
      if (event.kind === 'prompt') { job.view.prompt = event.prompt; job.view.state = 'waiting'; }
      else if (event.kind === 'dismiss' && job.view.prompt?.id === event.promptId) { delete job.view.prompt; job.view.state = 'running'; }
      else if (event.kind === 'info') job.view.message = event.message;
      else if (event.kind === 'link') {
        const links = job.view.links ?? [];
        if (links.length >= 16) throw new Error('Too many authentication links.');
        job.view.links = [...links, { label: event.label, url: event.url, ...(event.autoOpen ? { autoOpen: true } : {}) }];
      }
    } });
    job.answer = driver.answer; await driver.done;
    try { await this.options.refreshModels?.(request.provider, job.control.signal); }
    catch {
      job.control.signal.throwIfAborted();
      return 'Authentication saved. Model availability could not be refreshed; open a new session to retry.';
    }
    try { await this.saveFirstDefaultModel(request.provider); }
    catch { return 'Authentication saved. Could not save a default model; choose one in the settings.'; }
    return undefined;
  }

  private async saveFirstDefaultModel(provider: string): Promise<void> {
    const id = (FELAN_DEFAULT_MODEL_PER_PROVIDER as Readonly<Record<string, string>>)[provider];
    if (!id || !this.options.models.getAvailableSnapshot().some(model => model.provider === provider && model.id === id)) return;
    await updateDaemonGlobalSettings(this.options.agentDir, this.options.assertCurrent, settings => {
      if (settings.defaultProvider === undefined && settings.defaultModel === undefined) Object.assign(settings, { defaultProvider: provider, defaultModel: id });
    });
  }

  private async logout(job: Job, provider: string): Promise<string> {
    const credential = (await this.options.models.listCredentials({ signal: job.control.signal })).find(value => value.providerId === provider);
    if (!credential) throw commandError('not_found');
    await this.options.models.logout(provider, { signal: job.control.signal });
    job.committed = true;
    const name = clean(this.options.models.getProviders().find(value => value.id === provider)?.name ?? provider);
    const message = credential.type === 'oauth' ? `Logged out of ${name}`
      : `Removed stored API key for ${name}. Environment variables and models.json config are unchanged.`;
    try { await this.options.refreshModels?.(provider, job.control.signal); }
    catch { return `${message} Model availability could not be refreshed; open a new session to retry.`; }
    return message;
  }

  private async install(job: Job, request: Extract<SetupStart, { kind: 'dependencies' }>): Promise<string> {
    const lines = new Map<string, string>();
    const render = () => [...lines.values()].join('\n') || 'Saving extension choices…';
    const report = (label: string, status: string) => {
      if (job.control.signal.aborted) return;
      lines.set(label, `${label}: ${dependencyText(status, 4096)}`); job.view.message = render();
    };
    const results = await Promise.allSettled(request.choices.map(async choice => {
      job.control.signal.throwIfAborted(); this.options.assertCurrent();
      const dependency = this.dependencies.find(dependency => dependency.id === choice.id)!;
      if (choice.action === 'install') {
        report(dependency.label, 'Installing…');
        const result = await this.requestDependency(choice.id, { explicit: true, signal: job.control.signal,
          progress: value => report(dependency.label, value) });
        if (result.status !== 'installed') { report(dependency.label, `failed: ${result.message}`); throw new Error(result.message); }
        report(dependency.label, 'installed');
      } else if (choice.action !== 'skip') {
        await mergeDaemonGlobalSettings(this.options.agentDir, { extensions: [], builtinExtensions: { [dependency.extension]: choice.action === 'enable' } },
          () => { job.control.signal.throwIfAborted(); this.options.assertCurrent(); });
        report(dependency.label, `${choice.action}d`);
      }
    }));
    job.control.signal.throwIfAborted();
    if (results.some(result => result.status === 'rejected')) throw new DependencySetupError(`${render()}\nReview failed items in /dependencies.`);
    job.committed = true;
    return lines.size ? `${render()}\nNew sessions or an explicit reload pick up changes.` : 'Dependencies updated. New sessions or an explicit reload pick up changes.';
  }
}

class DependencySetupError extends Error {}

function installFailureReason(result: unknown): string | undefined {
  if (typeof result !== 'object' || result === null) return undefined;
  const reason = 'reason' in result ? result.reason : 'lastError' in result ? result.lastError : undefined;
  return typeof reason === 'string' && reason.trim() ? reason : undefined;
}

async function waitForResult<T>(work: Promise<T>, signal: AbortSignal | undefined, fallback: T): Promise<T> {
  if (!signal) return work;
  if (signal.aborted) return fallback;
  let abort!: () => void;
  const stopped = new Promise<T>(resolve => { abort = () => resolve(fallback); signal.addEventListener('abort', abort, { once: true }); });
  try { return await Promise.race([work, stopped]); }
  finally { signal.removeEventListener('abort', abort); }
}

function dependencyText(value: string, bytes: number): string {
  return boundedText(redact(clean(value).replace(/[\u2028\u2029]/gu, ' ')).trim(), bytes);
}

function dependencyMessage(value: string): string {
  const reason = dependencyText(value, 4095).replace(/[.!?]+\s+/gu, '; ') || 'The installed dependency is unavailable';
  return /[.!?]$/u.test(reason) ? reason : `${reason}.`;
}

function terminal(job: SetupJob): boolean { return ['completed', 'cancelled', 'failed'].includes(job.state); }
function clean(value: string): string { return boundedText(stripVTControlCharacters(value).replace(/[\u0000-\u001f\u007f-\u009f]/gu, ' '), 8192); }
function cancellableRuntime(runtime: AgentRuntime, signal: AbortSignal): AgentRuntime {
  return new Proxy(runtime, { get(target, key) {
    if (key === 'exec' || key === 'shell') return (...args: unknown[]) => {
      signal.throwIfAborted(); const index = key === 'exec' ? 2 : 1;
      const options = (args[index] ?? {}) as { signal?: AbortSignal };
      args[index] = { ...options, signal: options.signal ? AbortSignal.any([signal, options.signal]) : signal };
      return Reflect.apply(Reflect.get(target, key, target), target, args);
    };
    const value: unknown = Reflect.get(target, key, target); return typeof value === 'function' ? value.bind(target) : value;
  } });
}

function boundedText(value: string, bytes: number): string {
  if (Buffer.byteLength(value) <= bytes) return value;
  let result = ''; let size = 0;
  for (const point of value) { size += Buffer.byteLength(point); if (size > bytes) break; result += point; }
  return result;
}
