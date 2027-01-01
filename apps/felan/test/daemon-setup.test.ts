import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { SessionClient } from '../src/client/client.js';
import { HostSetupManager, type SetupManagerOptions } from '../src/providers/setup/manager.js';
import { AuthCleanupError, type startAuthWorker } from '../src/providers/setup/auth-driver.js';
import { DaemonConfiguration } from '../src/providers/configuration.js';
import { mergeDaemonGlobalSettings } from '../src/providers/global-settings.js';
import { FELAN_DEFAULT_MODEL_PER_PROVIDER } from '../src/providers/model-defaults.js';
import { SessionServer } from '../../daemon/src/daemon/server.js';
import { serverFixture, gate } from '../../daemon/test/fixtures/server.js';
import type { SetupDependency } from '../../daemon/src/setup/dependencies.js';

const cleanup: Array<() => Promise<void>> = [];
afterEach(async () => { for (const close of cleanup.splice(0).reverse()) await close(); vi.restoreAllMocks(); vi.unstubAllEnvs(); });

async function fixture(login?: typeof startAuthWorker, dependencies: readonly SetupDependency[] = [],
  dependencyInstalls: SetupManagerOptions['dependencyInstalls'] = 'ask', startupSettings?: SetupManagerOptions['startupSettings']) {
  const f = await serverFixture({ now: Date.now });
  const settingsPath = join(f.owner.target.agentDir, 'settings.json');
  if (startupSettings) await writeFile(settingsPath, JSON.stringify(startupSettings));
  const models = f.root.runtime.session.modelRuntime;
  const provider = models.getProviders().find(provider => provider.auth.apiKey?.login);
  if (!provider) throw new Error('Missing deterministic provider metadata.');
  const refreshModels = vi.fn(async (_provider: string, signal: AbortSignal) => f.registry.refreshModelAvailability(signal));
  const manager = new HostSetupManager({ agentDir: f.owner.target.agentDir, runtime: f.root.agentRuntime, models,
    dependencies, dependencyInstalls, ...(startupSettings ? { startupSettings } : {}), refreshModels, ...(login ? { login } : {}), assertCurrent: () => f.owner.assertCurrent(), open: vi.fn(async () => {}) });
  const server = new SessionServer({ registry: f.registry, models, setup: manager, version: 'fixture',
    configuration: new DaemonConfiguration({ agentDir: f.owner.target.agentDir, definitions: [], assertCurrent: () => f.owner.assertCurrent() }) });
  const clients: SessionClient[] = [];
  cleanup.push(async () => { clients.forEach(client => client.close()); server.close(); await manager.drain(); await server.settleCommands(); await f.dispose(); });
  await server.start();
  async function client() {
    const client = new SessionClient({ target: { kind: 'isolated', directory: f.directory, namespaceId: f.owner.target.namespaceId, storeRoots: [f.directory] },
      kind: 'tui', clientVersion: 'fixture', retries: 0 }); clients.push(client); await client.connect(); return client;
  }
  return { ...f, manager, client, settingsPath, refreshModels, start: { kind: 'login' as const, provider: provider.id, method: 'api_key' as const } };
}

it('refreshes the attached session model catalog after authentication and before reporting success', async () => {
  const complete = gate();
  const f = await fixture(async () => ({ done: complete.promise, answer: async () => {} }));
  const client = await f.client();
  const models = f.root.runtime.session.modelRuntime; const model = models.getModels()[0]!;
  let available = false;
  vi.spyOn(models, 'getAvailableSnapshot').mockImplementation(() => available ? [model] : []);
  vi.spyOn(models, 'getAvailable').mockImplementation(async () => { available = true; return [model]; });
  f.registry.projection(f.root.sessionId).refresh();
  expect(f.registry.projection(f.root.sessionId).snapshot().catalog.models).toEqual([]);
  await client.attach(f.root.sessionId);
  const start = await client.request('host.setup.start', f.start);
  if (start.outcome !== 'accepted') throw new Error('Setup did not start.');
  expect(f.refreshModels).not.toHaveBeenCalled(); complete.resolve();
  await vi.waitFor(() => expect(f.manager.read(start.result.id, client.capabilities!.attachmentId).state).toBe('completed'));
  expect(f.refreshModels).toHaveBeenCalledExactlyOnceWith(f.start.provider, expect.any(AbortSignal));
  await vi.waitFor(() => expect(client.getAttachment(f.root.sessionId)?.state.snapshot?.catalog.models)
    .toContainEqual(expect.objectContaining({ provider: model.provider, id: model.id })));
});

it.each([
  ['saves the provider default on the first login', undefined, true, { defaultProvider: 'openai-codex', defaultModel: FELAN_DEFAULT_MODEL_PER_PROVIDER['openai-codex'] }],
  ['keeps a default the user already has', { defaultProvider: 'anthropic', defaultModel: 'claude-opus-5' }, true, { defaultProvider: 'anthropic', defaultModel: 'claude-opus-5' }],
  ['saves no default the account cannot use', undefined, false, {}],
] as const)('%s', async (_name, saved, available, expected) => {
  const f = await fixture(async () => ({ done: Promise.resolve(), answer: async () => {} }), [], 'ask', saved ?? {});
  const models = f.root.runtime.session.modelRuntime;
  const model = models.getModels().find(({ provider, id }) => provider === 'openai-codex' && id === FELAN_DEFAULT_MODEL_PER_PROVIDER['openai-codex'])!;
  vi.spyOn(models, 'getAvailableSnapshot').mockReturnValue(available ? [model] : []);
  const job = f.manager.start({ kind: 'login', provider: 'openai-codex', method: 'oauth' }, 'owner');
  await vi.waitFor(() => expect(f.manager.read(job.id, 'owner')).toMatchObject({ state: 'completed', message: 'Authentication saved.' }));
  const { defaultProvider, defaultModel } = JSON.parse(await readFile(f.settingsPath, 'utf8'));
  expect({ ...(defaultProvider && { defaultProvider }), ...(defaultModel && { defaultModel }) }).toEqual(expected);
});

it('reports saved credentials and a refresh warning without exposing internal errors', async () => {
  const f = await fixture(async () => ({ done: Promise.resolve(), answer: async () => {} }));
  f.refreshModels.mockRejectedValueOnce(new Error('private-refresh-error'));
  const job = f.manager.start(f.start, 'owner');
  await vi.waitFor(() => expect(f.manager.read(job.id, 'owner').state).toBe('completed'));
  expect(f.manager.read(job.id, 'owner').message).toContain('Model availability could not be refreshed');
  expect(JSON.stringify(f.manager.read(job.id, 'owner'))).not.toContain('private-refresh-error');
});

it('carries secret answers only in ephemeral setup requests and scrubs completed client records', async () => {
  const received: string[] = [];
  const login: typeof startAuthWorker = async (_runtime, _start, options) => {
    const complete = gate();
    options.event({ kind: 'prompt', prompt: { id: 'secret', kind: 'input', message: 'API key', secret: true } });
    const abort = () => complete.resolve(); options.signal.addEventListener('abort', abort, { once: true });
    return { done: complete.promise.finally(() => options.signal.removeEventListener('abort', abort)),
      async answer(_id, text) { received.push(text); complete.resolve(); } };
  };
  const f = await fixture(login); const client = await f.client(); const other = await f.client();
  const start = await client.request('host.setup.start', f.start);
  if (start.outcome !== 'accepted') throw new Error('Setup did not start.');
  const jobId = start.result.id;
  await vi.waitFor(async () => expect(await client.request('host.setup.read', { jobId })).toMatchObject({ result: { state: 'waiting' } }));
  expect(await other.request('host.setup.read', { jobId })).toMatchObject({ outcome: 'rejected', error: { code: 'forbidden' } });
  const secret = 'synthetic-key-must-not-be-retained';
  expect(await client.request('host.setup.answer', { jobId, promptId: 'secret', text: secret })).toMatchObject({ outcome: 'accepted' });
  expect(received).toEqual([secret]);
  await vi.waitFor(async () => expect(await client.request('host.setup.read', { jobId })).toMatchObject({ result: { state: 'completed' } }));
  expect(JSON.stringify(f.store.snapshot())).not.toContain(secret);
  expect(f.store.snapshot().requests.some(request => request.op === 'host.setup.answer')).toBe(false);
  const retained = Reflect.get(client, 'records') as Map<string, unknown>;
  expect(JSON.stringify([...retained.values()])).not.toContain(secret);
});

it('cancels active setup on owner disconnect and does not transfer it to another client', async () => {
  const cancelled = gate();
  const login: typeof startAuthWorker = async (_runtime, _start, options) => {
    options.event({ kind: 'prompt', prompt: { id: 'code', kind: 'input', message: 'Code', secret: true } });
    options.signal.addEventListener('abort', () => cancelled.resolve(), { once: true });
    return { done: cancelled.promise, answer: async () => {} };
  };
  const f = await fixture(login); const client = await f.client();
  const start = await client.request('host.setup.start', f.start);
  if (start.outcome !== 'accepted') throw new Error('Setup did not start.');
  await vi.waitFor(() => expect(f.manager.read(start.result.id, client.capabilities!.attachmentId).state).toBe('waiting'));
  client.close(); await cancelled.promise; await f.manager.drain();
  const other = await f.client();
  expect(await other.request('host.setup.read', { jobId: start.result.id })).toMatchObject({ outcome: 'rejected' });
});

function dependency(id: string, extension: string, fields: Partial<SetupDependency> = {}): SetupDependency {
  return { id, extension, label: id, description: `${id} dependency`, purpose: `${id} purpose`, check: async () => ({ available: false }), ...fields };
}

it('checks extension state and detects ready dependencies before applying install policy', async () => {
  const approve = vi.fn(async () => true);
  const check = vi.fn(async () => ({ available: true, source: 'path' as const }));
  const install = vi.fn();
  const f = await fixture(undefined, [dependency('disabled', 'browser', { check, install }),
    dependency('ready', 'markitdown', { check, install }), dependency('detect', 'backgroundBash'),
    dependency('missing', 'rtkOptimizer', { install })], 'deny', { builtinExtensions: { browser: false } });
  const before = await readFile(f.settingsPath, 'utf8');
  const ensure = (id: string) => f.manager.ensureDependency(id, { approve });
  await expect(ensure('unknown')).resolves.toEqual({ status: 'unavailable', message: 'Unknown runtime dependency.' });
  await expect(ensure('disabled')).resolves.toMatchObject({ status: 'unavailable', message: 'The extension is disabled.' });
  expect(check).not.toHaveBeenCalled();
  await expect(ensure('ready')).resolves.toEqual({ status: 'installed' });
  expect(check).toHaveBeenCalledOnce();
  await expect(ensure('detect')).resolves.toMatchObject({ status: 'unavailable', message: 'No managed installer is available for this dependency.' });
  await expect(ensure('missing')).resolves.toMatchObject({ status: 'unavailable', message: 'Host policy denies dependency installation.' });
  const job = f.manager.start({ kind: 'dependencies', choices: [{ id: 'missing', action: 'install' }] }, 'owner');
  await vi.waitFor(() => expect(f.manager.read(job.id, 'owner')).toMatchObject({ state: 'failed', message: expect.stringContaining('Host policy denies') }));
  expect(await readFile(f.settingsPath, 'utf8')).toBe(before);
  expect(install).not.toHaveBeenCalled(); expect(approve).not.toHaveBeenCalled();
  const status = await f.manager.status();
  expect(status.dependencyInstalls).toBe('deny');
  expect(status.dependencies.every(row => !row.installable && !row.needsSetup)).toBe(true);
  expect(status.dependencies[1]).toMatchObject({ purpose: 'ready purpose', available: true, source: 'path', installing: false });
});

it('reports dependency status without triggering an install and ignores old approvals and skips', async () => {
  const install = vi.fn();
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { timing: 'start', install })], 'allow', {
    felanTui: { onboarding: { schemaVersion: 1, extensions: { rtkOptimizer: 1 }, runtimeVersions: { rtkOptimizer: '1.0.0' } } },
  });
  const before = await readFile(f.settingsPath, 'utf8');
  const client = await f.client();
  expect(await client.request('host.setup.status', {})).toMatchObject({ outcome: 'accepted', result: { dependencyInstalls: 'allow', dependencies: [{
    id: 'rtk', enabled: true, available: false, purpose: 'rtk purpose', timing: 'start', installing: false, needsSetup: false, installable: true,
  }] } });
  expect(() => f.manager.start({ kind: 'dependencies', choices: [{ id: 'rtk', action: 'install' }], confirmed: false } as never, 'owner')).toThrow();
  const skipped = f.manager.start({ kind: 'dependencies', choices: [{ id: 'rtk', action: 'skip' }] }, 'owner');
  await vi.waitFor(() => expect(f.manager.read(skipped.id, 'owner').state).toBe('completed'));
  expect(await readFile(f.settingsPath, 'utf8')).toBe(before);
  expect(install).not.toHaveBeenCalled();
});

it('runs different dependencies concurrently, including while an explicit job is in progress', async () => {
  const release = gate(); const started: string[] = []; let installed = false;
  const good = dependency('Good', 'browser', { check: async () => ({ available: installed }),
    install: async (_runtime, progress) => { started.push('Good'); progress('Downloading…'); await release.promise; installed = true; } });
  const bad = dependency('Bad', 'markitdown', { install: async () => { started.push('Bad'); await release.promise; return { reason: 'Download refused.' }; } });
  const other = dependency('auto', 'rtkOptimizer', { check: async () => ({ available: installed }),
    install: async () => { started.push('auto'); await release.promise; installed = true; } });
  const f = await fixture(undefined, [good, bad, other], 'allow'); cleanup.push(async () => release.resolve());
  const job = f.manager.start({ kind: 'dependencies', choices: [{ id: 'Good', action: 'install' }, { id: 'Bad', action: 'install' }] }, 'owner');
  const automatic = f.manager.ensureDependency('auto');
  await vi.waitFor(() => expect(started.toSorted()).toEqual(['Bad', 'Good', 'auto']));
  expect(f.manager.read(job.id, 'owner').message).toBe('Good: Downloading…\nBad: Installing…');
  release.resolve();
  await expect(automatic).resolves.toEqual({ status: 'installed' });
  await vi.waitFor(() => expect(f.manager.read(job.id, 'owner').state).toBe('failed'));
  expect(f.manager.read(job.id, 'owner').message).toBe('Good: installed\nBad: failed: Download refused.\nReview failed items in /dependencies.');
  expect((await f.manager.status()).dependencies[1]).toMatchObject({ id: 'Bad', needsSetup: false, failure: 'Download refused.' });
});

it('shares an installer while caller cancellation detaches only that caller', async () => {
  const release = gate(); let installed = false;
  const install = vi.fn(async () => { await release.promise; installed = true; });
  const approve = vi.fn(async () => true);
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { check: async () => ({ available: installed }), install })], 'allow');
  cleanup.push(async () => release.resolve());
  const control = new AbortController();
  const first = f.manager.ensureDependency('rtk', { signal: control.signal, approve });
  const second = f.manager.ensureDependency('rtk', { approve });
  expect(f.manager.dependencyInstalling('rtk')).toBe(true);
  await vi.waitFor(() => expect(install).toHaveBeenCalledOnce());
  control.abort();
  await expect(first).resolves.toMatchObject({ status: 'cancelled' });
  expect(f.manager.dependencyInstalling('rtk')).toBe(true);
  release.resolve(); await expect(second).resolves.toEqual({ status: 'installed' });
  expect(f.manager.dependencyInstalling('rtk')).toBe(false);
  expect(install).toHaveBeenCalledOnce(); expect(approve).not.toHaveBeenCalled();
});

it('remembers a sanitized refusal from the installer until an explicit retry', async () => {
  let installed = false;
  const install = vi.fn(async () => { installed = true; }).mockRejectedValueOnce(new Error('\u001b[33mDownload refused\nBearer fake-auth'));
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { timing: 'start', check: async () => ({ available: installed, source: 'managed' }), install })], 'allow');
  const expected = { status: 'unavailable', message: 'Download refused Bearer [redacted].' };
  await expect(f.manager.ensureDependency('rtk')).resolves.toEqual(expected);
  await expect(f.manager.ensureDependency('rtk')).resolves.toEqual(expected);
  expect(install).toHaveBeenCalledOnce();
  const status = await f.manager.status();
  const row = { id: 'rtk', label: 'rtk', description: 'rtk dependency', enabled: true, available: false, installable: true, needsSetup: false };
  expect(status).toEqual({ providers: status.providers, credentials: status.credentials, dependencyInstalls: 'allow', dependencies: [
    { ...row, purpose: 'rtk purpose', timing: 'start', source: 'managed', installing: false, failure: expected.message },
  ] });
  const catalog = { providers: status.providers, credentials: status.credentials, dependencies: [row] };
  expect(await f.manager.catalog()).toEqual(catalog);
  const client = await f.client();
  expect(await client.request('host.setup.status', {})).toEqual({ v: 1, re: expect.any(String), outcome: 'accepted', result: status });
  expect(await client.request('host.setup.catalog', {})).toEqual({ v: 1, re: expect.any(String), outcome: 'accepted', result: catalog });
  const job = f.manager.start({ kind: 'dependencies', choices: [{ id: 'rtk', action: 'install' }] }, 'owner');
  await vi.waitFor(() => expect(f.manager.read(job.id, 'owner').state).toBe('completed'));
  expect(install).toHaveBeenCalledTimes(2);
  expect((await f.manager.status()).dependencies[0]).not.toHaveProperty('failure');
});

it('keeps ordinary words in a failure reason that happen to equal an environment value', async () => {
  vi.stubEnv('EDITOR', 'code');
  const install = vi.fn(async () => { throw new Error('curl exited with code 22'); });
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { check: async () => ({ available: false }), install })], 'allow');
  await expect(f.manager.ensureDependency('rtk')).resolves.toEqual({ status: 'unavailable', message: 'curl exited with code 22.' });
});

it('remembers the sanitized bounded post-install probe reason when the installer supplies none', async () => {
  const check = vi.fn<SetupDependency['check']>().mockResolvedValueOnce({ available: false })
    .mockResolvedValueOnce({ available: false, reason: `Invalid binary\n${'😀'.repeat(4096)}` });
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { check, install: vi.fn(async () => {}) })], 'allow');
  const result = await f.manager.ensureDependency('rtk');
  expect(result).toMatchObject({ status: 'unavailable', message: expect.stringMatching(/^Invalid binary [😀]+\.$/u) });
  if (result.status !== 'installed') expect(Buffer.byteLength(result.message)).toBeLessThanOrEqual(4096);
  expect(check).toHaveBeenCalledTimes(2);
});

it('asks once, remembers a refusal but not having nobody to ask, and permits a local retry without another prompt', async () => {
  const release = gate(); let installed = false;
  const approve = vi.fn(async () => { await release.promise; return false; });
  const install = vi.fn(async () => { installed = true; });
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { check: async () => ({ available: installed }), install }),
    dependency('browser', 'browser', { install })]); cleanup.push(async () => release.resolve());
  const first = f.manager.ensureDependency('rtk', { approve });
  const second = f.manager.ensureDependency('rtk', { approve });
  await vi.waitFor(() => expect(approve).toHaveBeenCalledOnce());
  release.resolve();
  const refused = { status: 'cancelled', message: 'Dependency installation was not approved.' };
  expect(await Promise.all([first, second])).toEqual([refused, refused]);
  await expect(f.manager.ensureDependency('rtk', { approve })).resolves.toEqual(refused);
  expect(approve).toHaveBeenCalledOnce();
  const nobody = { status: 'unavailable', message: 'Dependency installation requires a local console.' };
  await expect(f.manager.ensureDependency('browser')).resolves.toEqual(nobody);
  await expect(f.manager.ensureDependency('browser', { approve: async () => undefined })).resolves.toEqual(nobody);
  expect((await f.manager.status()).dependencies.find(row => row.id === 'browser')).not.toHaveProperty('failure');
  await expect(f.manager.ensureDependency('browser', { approve })).resolves.toEqual(refused);
  expect(approve).toHaveBeenCalledTimes(2); expect(install).not.toHaveBeenCalled();
  const job = f.manager.start({ kind: 'dependencies', choices: [{ id: 'rtk', action: 'install' }] }, 'owner');
  await vi.waitFor(() => expect(f.manager.read(job.id, 'owner').state).toBe('completed'));
  expect(install).toHaveBeenCalledOnce(); expect(approve).toHaveBeenCalledTimes(2);
});

it('uses an explicit local install to resolve an in-flight consent question without starting a second installer', async () => {
  const awaiting = gate(); const release = gate(); let installed = false;
  const approve = vi.fn(async (signal?: AbortSignal) => {
    awaiting.resolve();
    await new Promise<void>(resolve => signal!.addEventListener('abort', () => resolve(), { once: true }));
    return false;
  });
  const install = vi.fn(async () => { await release.promise; installed = true; });
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { check: async () => ({ available: installed }), install })]);
  cleanup.push(async () => release.resolve());
  const first = f.manager.ensureDependency('rtk', { approve }); await awaiting.promise;
  const job = f.manager.start({ kind: 'dependencies', choices: [{ id: 'rtk', action: 'install' }] }, 'owner');
  await vi.waitFor(() => expect(install).toHaveBeenCalledOnce()); release.resolve();
  await expect(first).resolves.toEqual({ status: 'installed' });
  await vi.waitFor(() => expect(f.manager.read(job.id, 'owner').state).toBe('completed'));
  expect(install).toHaveBeenCalledOnce();
});

it('does not install if the extension is disabled while approval is pending', async () => {
  const awaiting = gate(); const release = gate();
  const install = vi.fn();
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { install })]);
  cleanup.push(async () => release.resolve());
  const ensuring = f.manager.ensureDependency('rtk', { approve: async () => { awaiting.resolve(); await release.promise; return true; } });
  await awaiting.promise;
  const job = f.manager.start({ kind: 'dependencies', choices: [{ id: 'rtk', action: 'disable' }] }, 'owner');
  await vi.waitFor(() => expect(f.manager.read(job.id, 'owner').state).toBe('completed'));
  release.resolve();
  await expect(ensuring).resolves.toEqual({ status: 'unavailable', message: 'The extension is disabled.' });
  expect(install).not.toHaveBeenCalled();
});

it('drains native install work before releasing it without recording cancellation as a failure', async () => {
  const started = gate(); const stopped = gate(); const release = gate();
  const install = vi.fn<NonNullable<SetupDependency['install']>>().mockImplementationOnce(async runtime => { await runtime.exec('fake-installer', []); });
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { install })], 'allow'); cleanup.push(async () => release.resolve());
  const exec = f.root.agentRuntime.exec.bind(f.root.agentRuntime);
  vi.spyOn(f.root.agentRuntime, 'exec').mockImplementation(async (command, args, options) => {
    if (command !== 'fake-installer') return exec(command, args, options);
    options!.signal!.addEventListener('abort', () => stopped.resolve(), { once: true });
    started.resolve(); await release.promise; throw new Error('Fake installer stopped.');
  });
  const cancelledBefore = new AbortController(); cancelledBefore.abort();
  await expect(f.manager.ensureDependency('rtk', { signal: cancelledBefore.signal })).resolves.toMatchObject({ status: 'cancelled' });
  expect(install).not.toHaveBeenCalled();
  const ensuring = f.manager.ensureDependency('rtk'); await started.promise;
  let drained = false; const draining = f.manager.drain().then(() => { drained = true; });
  await stopped.promise;
  expect(drained).toBe(false); expect(f.manager.dependencyInstalling('rtk')).toBe(true);
  release.resolve(); await draining;
  await expect(ensuring).resolves.toMatchObject({ status: 'cancelled' });
  f.manager.endDrain();
  expect((await f.manager.status()).dependencies[0]).not.toHaveProperty('failure');
  await f.manager.ensureDependency('rtk');
  expect(install).toHaveBeenCalledTimes(2);
});

it('makes only enabled, missing startup dependencies ready and remembers a throwing installer', async () => {
  const release = gate(); const visible = vi.fn(async () => { await release.promise; throw new Error('Startup download refused.'); });
  const ignored = vi.fn();
  const installed = vi.fn(async () => ({ available: true }));
  const disabled = vi.fn(async () => ({ available: false }));
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { timing: 'start', install: visible }),
    dependency('ready', 'markitdown', { timing: 'start', install: ignored, check: installed }),
    dependency('disabled', 'browser', { timing: 'start', install: ignored, check: disabled }),
    dependency('browser', 'browser', { timing: 'first-use', install: ignored }),
    dependency('requested', 'claudeCode', { install: ignored })], 'allow', { builtinExtensions: { browser: false } });
  cleanup.push(async () => release.resolve());
  expect(() => f.manager.startDependencyInstalls()).not.toThrow();
  expect(f.manager.dependencyInstalling('rtk')).toBe(true); expect(f.manager.dependencyInstalling('ready')).toBe(true);
  for (const id of ['disabled', 'browser', 'requested']) expect(f.manager.dependencyInstalling(id)).toBe(false);
  await vi.waitFor(() => expect(visible).toHaveBeenCalledOnce());
  await vi.waitFor(() => expect(f.manager.dependencyInstalling('ready')).toBe(false));
  expect((await f.manager.status()).dependencies[0]).toMatchObject({ installing: true });
  expect(ignored).not.toHaveBeenCalled();
  release.resolve();
  await vi.waitFor(() => expect(f.manager.dependencyInstalling('rtk')).toBe(false));
  expect((await f.manager.status()).dependencies[0]).toMatchObject({ failure: 'Startup download refused.', installing: false });
});

it.each(['ask', 'deny'] as const)('leaves startup dependencies alone under %s policy', async policy => {
  const check = vi.fn(); const install = vi.fn();
  const f = await fixture(undefined, [dependency('rtk', 'rtkOptimizer', { timing: 'start', check, install })], policy);
  f.manager.startDependencyInstalls();
  expect(f.manager.dependencyInstalling('rtk')).toBe(false);
  await f.manager.drain();
  expect(check).not.toHaveBeenCalled(); expect(install).not.toHaveBeenCalled();
});

it('persists enable and disable settings via dependency jobs without installing', async () => {
  const install = vi.fn();
  const f = await fixture(undefined, [dependency('browser', 'browser', { install })], 'allow');
  for (const action of ['disable', 'enable'] as const) {
    const job = f.manager.start({ kind: 'dependencies', choices: [{ id: 'browser', action }] }, 'owner');
    await vi.waitFor(() => expect(f.manager.read(job.id, 'owner').state).toBe('completed'));
    expect((await f.manager.catalog()).dependencies[0]).toMatchObject({ enabled: action === 'enable', installable: action === 'enable', needsSetup: false });
  }
  expect(install).not.toHaveBeenCalled();
});

it('reports a model provider only for an enabled, available model dependency', async () => {
  let available = true; let failing = false;
  const check = vi.fn(async () => { if (failing) throw new Error('private-detection-error'); return { available }; });
  const models: SetupDependency = { id: 'models', extension: 'claudeCode', purpose: 'Models', label: 'Models', description: 'Model dependency', providesModels: true, check };
  const tool: SetupDependency = { id: 'tool', extension: 'browser', purpose: 'Tool', label: 'Tool', description: 'Tool dependency', check: async () => ({ available: true }) };
  const toolsOnly = await fixture(undefined, [tool]);
  expect(await toolsOnly.manager.modelProviderReady()).toBe(false);
  const f = await fixture(undefined, [tool, models]);
  expect(await f.manager.modelProviderReady()).toBe(true);
  available = false; expect(await f.manager.modelProviderReady()).toBe(false);
  available = true; failing = true; expect(await f.manager.modelProviderReady()).toBe(false);
  failing = false;
  const disabled = f.manager.start({ kind: 'dependencies', choices: [{ id: 'models', action: 'disable' }] }, 'owner');
  await vi.waitFor(() => expect(f.manager.read(disabled.id, 'owner').state).toBe('completed'));
  check.mockClear();
  expect(await f.manager.modelProviderReady()).toBe(false); expect(check).not.toHaveBeenCalled();
});

it('counts a model provider that has no dependency row and honors its built-in toggle', async () => {
  let available = false;
  const check = vi.fn(async () => ({ available }));
  const f = await serverFixture({ now: Date.now }); cleanup.push(() => f.dispose());
  const agentDir = f.owner.target.agentDir;
  const manager = new HostSetupManager({ agentDir, runtime: f.root.agentRuntime, models: f.root.runtime.session.modelRuntime,
    dependencyInstalls: 'ask', assertCurrent: () => f.owner.assertCurrent(), open: async () => {}, modelProviders: [{ extension: 'antigravity', check }] });
  expect(await manager.modelProviderReady()).toBe(false);
  available = true;
  expect(await manager.modelProviderReady()).toBe(true);
  expect(check).toHaveBeenLastCalledWith(f.root.agentRuntime);
  expect((await manager.catalog()).dependencies).toEqual([]);
  await mergeDaemonGlobalSettings(agentDir, { extensions: [], builtinExtensions: { antigravity: false } }, () => f.owner.assertCurrent());
  check.mockClear();
  expect(await manager.modelProviderReady()).toBe(false); expect(check).not.toHaveBeenCalled();
});

it('blocks further work and shutdown completion when an auth child cannot be cleaned up', async () => {
  const f = await serverFixture({ now: Date.now }); cleanup.push(() => f.dispose());
  const models = f.root.runtime.session.modelRuntime;
  const provider = models.getProviders().find(provider => provider.auth.apiKey?.login)!;
  const manager = new HostSetupManager({ agentDir: f.owner.target.agentDir, runtime: f.root.agentRuntime, models,
    dependencyInstalls: 'ask', assertCurrent: () => f.owner.assertCurrent(), dependencies: [], open: async () => {},
    login: async () => ({ done: Promise.reject(new AuthCleanupError('Failed to stop owned test process')), answer: async () => {} }) });
  const request = { kind: 'login' as const, provider: provider.id, method: 'api_key' as const };
  const job = manager.start(request, 'owner');
  await vi.waitFor(() => expect(manager.read(job.id, 'owner').state).toBe('failed'));
  await expect(manager.drain()).rejects.toBeInstanceOf(AuthCleanupError);
  expect(() => manager.start(request, 'owner')).toThrow();
});

it('reports authentication requirements before creating a session or starting a run', async () => {
  const f = await fixture(); const client = await f.client();
  vi.spyOn(f.root.runtime.session.modelRuntime, 'getAvailable').mockResolvedValue([]);
  const before = f.registry.list().length;
  expect(await client.request('sessions.create', { cwd: f.cwd })).toMatchObject({ outcome: 'rejected', error: { code: 'authentication_required' } });
  expect(f.registry.list()).toHaveLength(before);
  await client.attach(f.root.sessionId);
  expect(await client.request('prompt', { text: 'do not dispatch' }, { session: f.root.sessionId }))
    .toMatchObject({ outcome: 'rejected', error: { code: 'authentication_required' } });
  expect(f.store.session(f.root.sessionId).run.state).toBe('idle');
});


it('catalogs ambient methods, OAuth labels, subscriptions and safe configured sources', async () => {
  const f = await fixture(); const models = f.root.runtime.session.modelRuntime;
  const base = models.getProviders().find(provider => provider.auth.apiKey?.login)!;
  const oauth = models.getProviders().find(provider => provider.auth.oauth)!.auth.oauth!;
  const { login: _login, ...ambient } = base.auth.apiKey!;
  vi.spyOn(models, 'getProviders').mockReturnValue([
    { ...base, id: 'ambient', name: 'Zulu Ambient', auth: { apiKey: { ...ambient, name: 'Cloud credentials' } } },
    { ...base, id: 'dual', name: 'Alpha Dual', auth: { apiKey: base.auth.apiKey!, oauth: { ...oauth, isSubscription: true, loginLabel: 'Use subscription' } } },
  ]);
  vi.spyOn(models, 'getProviderAuthStatus').mockReturnValue({ configured: true, source: 'env', label: 'FIXTURE_API_KEY' });
  vi.spyOn(models, 'isUsingOAuth').mockImplementation(id => id === 'dual');
  vi.spyOn(models, 'listCredentials').mockResolvedValue([{ providerId: 'dual', type: 'oauth' }]);
  const catalog = await f.manager.catalog();
  expect(catalog.providers).toEqual([
    expect.objectContaining({ id: 'dual', methods: ['oauth', 'api_key'], apiKeyLogin: true, subscription: true, oauthLabel: 'Use subscription',
      status: { type: 'oauth', source: 'FIXTURE_API_KEY' } }),
    expect.objectContaining({ id: 'ambient', methods: ['api_key'], apiKeyLogin: false, apiKeyName: 'Cloud credentials',
      status: { type: 'api_key', source: 'FIXTURE_API_KEY' } }),
  ]);
  expect(catalog.credentials).toEqual([{ id: 'dual', label: 'Alpha Dual', type: 'oauth', subscription: true }]);
  expect(() => f.manager.start({ kind: 'login', provider: 'ambient', method: 'api_key' }, 'owner')).toThrow();
});

it('removes only stored credentials through the daemon and refreshes model availability', async () => {
  const f = await fixture(); const models = f.root.runtime.session.modelRuntime;
  vi.spyOn(models, 'listCredentials').mockResolvedValue([{ providerId: f.start.provider, type: 'api_key' }]);
  const logout = vi.spyOn(models, 'logout').mockResolvedValue(undefined);
  const client = await f.client();
  const response = await client.request('host.setup.start', { kind: 'logout', provider: f.start.provider });
  if (response.outcome !== 'accepted') throw new Error('Logout did not start.');
  await vi.waitFor(async () => expect(await client.request('host.setup.read', { jobId: response.result.id })).toMatchObject({ result: {
    kind: 'logout', state: 'completed', message: expect.stringContaining('Environment variables and models.json config are unchanged.'),
  } }));
  expect(logout).toHaveBeenCalledExactlyOnceWith(f.start.provider, { signal: expect.any(AbortSignal) });
  expect(f.refreshModels).toHaveBeenCalledExactlyOnceWith(f.start.provider, expect.any(AbortSignal));
});

it('does not invoke logout for providers without a stored credential', async () => {
  const f = await fixture(); const models = f.root.runtime.session.modelRuntime;
  vi.spyOn(models, 'listCredentials').mockResolvedValue([]);
  const logout = vi.spyOn(models, 'logout').mockResolvedValue(undefined);
  const job = f.manager.start({ kind: 'logout', provider: f.start.provider }, 'owner');
  await vi.waitFor(() => expect(f.manager.read(job.id, 'owner').state).toBe('failed'));
  expect(logout).not.toHaveBeenCalled();
});
