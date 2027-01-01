import { lstat, mkdir, open, readdir, rename, rm } from 'node:fs/promises';
import { extname, join } from 'node:path';
import { defineServiceProvider, reportWorkspaceBrowserPort } from '@felan-ai/daemon/provider';
import { BROWSER_LIVE_VIEW_SERVICE, type BrowserLiveViewService } from '@felan-ai/ext-browser/service';

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u;
const initializations = new Map<string, Promise<void>>();

function isSessionId(id: string): boolean {
  return id.length === 36 && UUID.test(id);
}

async function clearPreviousReports(directory: string): Promise<void> {
  const entries = await readdir(directory, { withFileTypes: true });
  for (const entry of entries) {
    const extension = extname(entry.name);
    if (entry.isFile() && (extension === '.json' || extension === '.tmp') && isSessionId(entry.name.slice(0, -extension.length))) {
      await rm(join(directory, entry.name), { force: true });
    }
  }
}

async function prepareDirectory(directory: string): Promise<void> {
  await mkdir(directory, { mode: 0o700 }).catch((error: NodeJS.ErrnoException) => {
    if (error.code !== 'EEXIST') throw error;
  });
  const stat = await lstat(directory);
  if (!stat.isDirectory() || stat.uid !== process.getuid!() || (stat.mode & 0o777) !== 0o700) {
    throw new Error('Browser live view requires a private directory.');
  }
  // The daemon owns this agent directory exclusively. No session can publish before this cleanup.
  let initialization = initializations.get(directory);
  if (!initialization) {
    initialization = clearPreviousReports(directory).catch(error => {
      initializations.delete(directory);
      throw error;
    });
    initializations.set(directory, initialization);
  }
  await initialization;
}

export default defineServiceProvider({
  scope: 'session',
  provides: [BROWSER_LIVE_VIEW_SERVICE],
  async create({ runtime, execution, sessionId, signal }) {
    // POSIX modes do not restrict access on Windows. Do not write a report file there without a private ACL.
    const writesLegacyReport = runtime.kind === 'host' && process.platform !== 'win32';
    const reportsInProcess = typeof runtime.connectLoopbackWebSocket === 'function';
    if (!writesLegacyReport && !reportsInProcess) return { implementations: [], async dispose() {} };

    let legacy: { path: string; temporary: string } | undefined;
    if (writesLegacyReport) {
      if (!execution) throw new Error('Browser live view requires a session execution port.');
      const directory = join(execution.context.resources.agentDir, 'browser-live-view');
      await prepareDirectory(directory);
      legacy = { path: join(directory, `${sessionId}.json`), temporary: join(directory, `${sessionId}.tmp`) };
    }

    const validSession = isSessionId(sessionId);
    let state: 'created' | 'active' | 'closed' = 'created';
    let tail = Promise.resolve();
    const enqueue = (callback: () => Promise<void>) => {
      const operation = tail.then(callback);
      tail = operation.catch(() => undefined);
      return operation;
    };
    const assertSession = (requested: unknown) => {
      if (state !== 'active') throw new Error('Browser live view is unavailable.');
      if (!validSession || requested !== sessionId) throw new Error('Invalid browser live view session.');
    };
    const withdrawLegacy = (path: string) => enqueue(() => rm(path, { force: true }));
    const value: BrowserLiveViewService = {
      report(request) {
        assertSession(request?.sessionId);
        const { port } = request;
        if (!Number.isInteger(port) || port < 1 || port > 65_535) throw new Error('Invalid browser live view port.');
        if (reportsInProcess) reportWorkspaceBrowserPort(runtime, sessionId, port);
        if (!legacy) return;
        const { path, temporary } = legacy;
        return enqueue(async () => {
          const file = await open(temporary, 'wx', 0o600);
          try {
            try {
              await file.chmod(0o600);
              await file.writeFile(JSON.stringify({ version: 1, sessionId, port }));
            } finally {
              await file.close();
            }
            await rename(temporary, path);
          } catch (error) {
            await rm(temporary, { force: true }).catch(() => undefined);
            throw error;
          }
        });
      },
      withdraw(request) {
        assertSession(request?.sessionId);
        if (reportsInProcess) reportWorkspaceBrowserPort(runtime, sessionId);
        if (legacy) return withdrawLegacy(legacy.path);
      },
    };
    return {
      implementations: [{ contract: BROWSER_LIVE_VIEW_SERVICE, value }],
      async activate() { signal.throwIfAborted(); if (state === 'created') state = 'active'; },
      async dispose() {
        const wasActive = state === 'active';
        state = 'closed';
        if (wasActive && reportsInProcess && validSession) reportWorkspaceBrowserPort(runtime, sessionId);
        if (legacy && validSession) await withdrawLegacy(legacy.path);
      },
    };
  },
});
