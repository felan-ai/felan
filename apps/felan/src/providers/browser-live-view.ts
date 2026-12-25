import { lstat, mkdir, open, readdir, rename, rm } from 'node:fs/promises';
import { extname, join } from 'node:path';
import { defineServiceProvider } from '@felan-ai/daemon/provider';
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
    // POSIX modes do not restrict access on Windows. Do not publish without a private ACL.
    if (runtime.kind !== 'host' || process.platform === 'win32') return { implementations: [], async dispose() {} };
    if (!execution) throw new Error('Browser live view requires a session execution port.');
    const directory = join(execution.context.resources.agentDir, 'browser-live-view');
    await prepareDirectory(directory);

    const validSession = isSessionId(sessionId);
    const path = join(directory, `${sessionId}.json`);
    const temporary = join(directory, `${sessionId}.tmp`);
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
    const withdraw = () => rm(path, { force: true });
    const value: BrowserLiveViewService = {
      report(request) {
        assertSession(request?.sessionId);
        const { port } = request;
        if (!Number.isInteger(port) || port < 1 || port > 65_535) throw new Error('Invalid browser live view port.');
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
        return enqueue(withdraw);
      },
    };
    return {
      implementations: [{ contract: BROWSER_LIVE_VIEW_SERVICE, value }],
      async activate() { signal.throwIfAborted(); if (state === 'created') state = 'active'; },
      dispose() {
        state = 'closed';
        return validSession ? enqueue(withdraw) : Promise.resolve();
      },
    };
  },
});
