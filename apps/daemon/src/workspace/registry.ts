import type { HostModel } from '../daemon/host-services.js';
import type { SessionRegistry } from '../daemon/registry.js';
import { workspaceError } from './errors.js';
import { WorkspaceService } from './index.js';
import { hasCode } from './paths.js';

export function createRegistryWorkspace(registry: SessionRegistry, model: HostModel | undefined, signal: AbortSignal) {
  const workspace = new WorkspaceService({
    retainSession: session => registry.retainWorkspace(session),
    onWatchActivity: (session, runtime) => registry.refreshWatchedGit(session, runtime),
    onTerminalActivity: (session, runtime) => registry.refreshTerminalGit(session, runtime),
    async lookup(session) {
      const metadata = registry.options.store.findSessionMetadata(session);
      if (!metadata || metadata.deletedAt !== undefined) throw workspaceError('not_found', 'Session is not registered.');
      if (metadata.state === 'closed') throw workspaceError('unavailable', 'The session is closed.');
      try {
        const { agentRuntime: runtime } = await registry.restore(session);
        return { runtime, folder: runtime.cwd };
      } catch (error) {
        if (error instanceof Error && 'path' in error && error.path === metadata.cwd && hasCode(error, 'ENOENT', 'ENOTDIR')) return;
        throw error;
      }
    },
    bindTerminalSession: (session, close) => registry.registerService(session, {
      disposeWhenIdle: true, busy: () => true, settle: close, dispose: close,
    }),
    ...(model ? { ask: async prompt => (await model.invoke(prompt, signal)).text } : {}),
  });
  const unbind = registry.observeWorkspaceDisposal((session, runtime) => workspace.releaseRuntime(session, runtime));
  const unobserve = registry.observe(event => {
    if (!('change' in event)) return;
    const { change } = event;
    if (change.type === 'tool.updated' && 'tool' in change && change.tool.state !== 'running') workspace.refresh(event.session);
    if (change.type === 'metadata.updated' && 'state' in change && change.state === 'closed') {
      void workspace.sessionClosed(event.session).catch(() => {});
    }
  }, session => {
    if (registry.options.store.findSessionMetadata(session)?.deletedAt !== undefined) {
      void workspace.sessionClosed(session).catch(() => {});
    } else workspace.rebind(session, registry.binding(session)?.agentRuntime);
  });
  return { workspace, close: () => { unobserve(); return workspace.close().finally(unbind); } };
}
