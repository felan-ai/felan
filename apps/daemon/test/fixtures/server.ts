import type { HostConfiguration } from '../../src/daemon/host-services.js';
import type { ProcessAdapter } from '../../src/daemon/process-adapter.js';
import { randomUUID } from 'node:crypto';
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { closeSync, realpathSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { isAbsolute, join, relative, sep } from 'node:path';
import { HostAgentRuntime, InMemoryCredentialStore, ModelRuntime, createAssistantMessageEventStream, type AssistantMessage, type Context, type ExtensionAPI, type ExtensionConfigDefinition } from '@felan-ai/agent-core';
import { DaemonControlStore } from '../../src/daemon/control-store.js';
import { createTestSessionLifecycle } from './session-runtime.js';
import type { SessionExtensionBindings as ProfileExtensionBindings, SessionExtensionContext as ProfileExtensionContext } from '../../src/daemon/session-execution.js';
import { acquireNamespaceLifetimeLock, type DaemonOwnership } from '../../src/daemon/ownership.js';
import type { SessionRuntime } from '../../src/daemon/session-runtime.js';
import type { SessionLifecycleOptions } from '../../src/daemon/session-lifecycle.js';
import type { RuntimeFactory } from '../../src/runtime-factory.js';
import { SessionRegistry, type RegistryOptions } from '../../src/daemon/registry.js';
import { canonicalProspectivePath, identityFor, privateDirectory, resolveDaemonTarget } from '../../src/daemon/target.js';
import { assistant, now, offlineModel } from './registry.js';

export { now, requestId } from './registry.js';
// Remote publication waits for the first prompt, so connector fixtures seed one.
export function startedSession<T extends { runtime: { session: { sessionManager: { appendMessage(message: never): unknown } } } }>(session: T): T {
  session.runtime.session.sessionManager.appendMessage({ role: 'user', content: [{ type: 'text', text: 'start' }], timestamp: now } as never);
  return session;
}
export function gate() {
  let resolve!: () => void;
  const promise = new Promise<void>(done => { resolve = done; });
  return { promise, resolve };
}

export async function serverFixture(options: { now?: () => number; workspaceViewers?: RegistryOptions['workspaceViewers']; onStream?: () => Promise<void>; extension?: (pi: ExtensionAPI) => void;
  /** Scripts the model: the content of each response, given the request context. Tool calls end the response with `toolUse`. */
  respond?: (context: Context) => AssistantMessage['content'];
  namespace?: (directory: string) => string;
  configDefinitions?: readonly ExtensionConfigDefinition[];
  configuration?: HostConfiguration;
  deferActivation?: boolean;
  builtins?: readonly string[];
  extensionPackages?: readonly string[];
  composition?: SessionRuntime;
  processAdapter?: ProcessAdapter;
  createComposition?: (runtimeFactory: RuntimeFactory) => SessionRuntime;
  openServiceScope?: SessionLifecycleOptions['openServiceScope'];
  servicesFactory?: (registry: SessionRegistry) => RegistryOptions['services'];
  onBind?: (context: ProfileExtensionContext) => void;
  extensionUi?: (context: ProfileExtensionContext, registry: SessionRegistry) => { context: NonNullable<ProfileExtensionBindings['uiContext']>; dispose(): void | Promise<void> };
  compaction?: { reserveTokens: number; keepRecentTokens: number }; skill?: boolean } = {}) {
  const directory = realpathSync.native(await mkdtemp(join(tmpdir(), 's7-')));
  const cwd = join(directory, 'work'); const agentDir = join(directory, 'agent');
  await mkdir(cwd); await mkdir(agentDir, { mode: 0o700 }); await mkdir(join(directory, 'runtime'), { mode: 0o700 });
  if (options.skill) {
    const skills = join(cwd, '.agents', 'skills', 'shared-test-skill'); await mkdir(skills, { recursive: true });
    await writeFile(join(skills, 'SKILL.md'), '---\nname: shared-test-skill\ndescription: Private fixture skill\n---\nLoaded skill instructions from private fixture.\n');
  }
  const target = resolveDaemonTarget({ kind: 'isolated', directory, namespaceId: options.namespace?.(directory) ?? randomUUID(), storeRoots: [directory] });
  // Windows IPC requires a real namespace lock even when store ownership is synthetic.
  let lifetime = process.platform === 'win32' ? await (async () => {
    privateDirectory(target.accountDirectory, target.principal);
    return acquireNamespaceLifetimeLock(target);
  })() : undefined;
  let released = false; const releaseListeners = new Set<() => void>();
  function release() {
    if (released) return;
    if (lifetime) closeSync(lifetime.fd);
    released = true; for (const listener of releaseListeners) listener(); releaseListeners.clear();
  }
  const owner = {
    target, identity: identityFor(target, randomUUID()), get lockStamp() { return lifetime?.lockStamp; },
    assertCurrent() {},
    assertOwnsPath(input: string) {
      const path = canonicalProspectivePath(input); const child = relative(directory, path);
      if (child === '..' || child.startsWith(`..${sep}`) || isAbsolute(child)) throw new Error('Outside private server fixture');
      return path;
    },
    async ownRoot(input: string) { owner.assertOwnsPath(input); },
    watchPath: () => () => {}, onLost: () => () => {},
    onReleased(listener: () => void) { if (released) listener(); else releaseListeners.add(listener); },
  } as unknown as DaemonOwnership;
  try {
    let registry: SessionRegistry | undefined;
    const makeStore = () => new DaemonControlStore(owner, { now: options.now ?? (() => now) });
    let store = makeStore();
    await writeFile(join(agentDir, 'settings.json'), JSON.stringify({
      ...(options.compaction ? { compaction: options.compaction } : {}) }));
    const runtimeFactory: RuntimeFactory = request => registry!.wrapOpeningRuntime(new HostAgentRuntime(request.cwd, request), request.rootSessionId);
    const composition = options.createComposition?.(runtimeFactory) ?? options.composition;
    const profile = await createTestSessionLifecycle({ agentDir, homeDir: directory, ...(options.deferActivation ? { deferActivation: true } : {}),
      ...(options.extensionPackages ? { extensionAllowlist: options.extensionPackages } : {}),
      ...(composition ? { composition } : {}), definitions: options.configDefinitions ?? [],
      ...(options.openServiceScope ? { openServiceScope: options.openServiceScope } : {}),
      ...(options.skill ? { skillPaths: [join(cwd, '.agents', 'skills')] } : {}),
      runtimeFactory,
      ...(options.configuration ? { configuration: () => options.configuration! } : {}),
      createModelRuntime: async () => {
        const models = await ModelRuntime.create({ modelsPath: null, credentials: new InMemoryCredentialStore(), refreshOnCreate: false });
        models.registerProvider('offline', { api: 'openai-completions', baseUrl: offlineModel.baseUrl, apiKey: 'fixture', models: [offlineModel], streamSimple: (_model, context) => {
          const stream = createAssistantMessageEventStream();
          void Promise.resolve().then(options.onStream).then(() => {
            if (!options.respond) { stream.push({ type: 'done', reason: 'stop', message: assistant() }); return; }
            const content = options.respond(context);
            const reason = content.some(part => part.type === 'toolCall') ? 'toolUse' as const : 'stop' as const;
            stream.push({ type: 'done', reason, message: { ...assistant(), content, stopReason: reason } });
          });
          return stream;
        } });
        return models;
      } });
    let installedServices: RegistryOptions['services'] | undefined;
    const makeRegistry = () => new SessionRegistry({ owner, store, lifecycle: profile, now: options.now ?? (() => now), idleMs: 0,
      ...(options.workspaceViewers ? { workspaceViewers: options.workspaceViewers } : {}),
      ...(composition?.acquireRun ? { acquireRun: composition.acquireRun.bind(composition) } : {}),
      ...(options.processAdapter ?? composition?.processAdapter ? { processAdapter: options.processAdapter ?? composition!.processAdapter! } : {}),
      services: input => {
        if (options.servicesFactory) return (installedServices ??= options.servicesFactory(registry!))(input);
        return { getExecutionPolicy: input.getExecutionPolicy, extensions: {
        configuration: async () => options.configDefinitions ?? [], bind: async context => {
          options.onBind?.(context);
          const ui = options.extensionUi?.(context, registry!);
          return { importExtension: context.importExtension, dispose: async () => { await ui?.dispose(); },
            ...(ui ? { uiContext: ui.context } : {}),
            ...(options.extension ? { inlineExtensions: [{ name: 'synthetic', factory: options.extension }] } : {}) };
        },
        } };
      } });
    registry = makeRegistry();
    const root = await registry.create({ cwd, target: { kind: 'new' }, model: offlineModel });
    return { directory, cwd, store, owner, profile, registry, root,
      async restartRegistry() {
        await registry!.shutdown(); store.close();
        installedServices = undefined; store = makeStore(); registry = makeRegistry();
        return { registry, store };
      },
      async resetIpcOwnership() {
        if (process.platform !== 'win32') return;
        release(); lifetime = await acquireNamespaceLifetimeLock(target); released = false;
      },
      async dispose() { await registry!.shutdown(); store.close(); await profile.dispose(); release(); await rm(directory, { recursive: true, force: true }); } };
  } catch (error) { release(); throw error; }
}
