import { basename, dirname, isAbsolute, join, resolve } from 'node:path';
import { LIMITS } from '@felan-ai/session-protocol';
import type { DetachedProcessInspection, ProcessAdapter, ProcessRecord } from '@felan-ai/daemon/provider';
import { BackgroundBashManager, type BackgroundBashInfo } from '@felan-ai/ext-background-bash';

export function createLocalProcessAdapter(): ProcessAdapter {
  return {
    storageDirectory: runtime => join(runtime.storage('session').root, 'background-bash'),
    describeJob(_runtime, path, bytes): ProcessRecord | undefined {
      if (basename(path) !== 'info.json') return undefined;
      if (bytes.byteLength > 64 * 1024) throw new Error('Invalid background job record.');
      let info: BackgroundBashInfo;
      try { info = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes)) as BackgroundBashInfo; }
      catch { throw new Error('Invalid background job record.'); }
      if (!info || typeof info.id !== 'string' || !/^bash-\d{14}-[a-f0-9]{6}$/u.test(info.id)
        || typeof info.infoPath !== 'string' || resolve(info.infoPath) !== path
        || typeof info.jobDir !== 'string' || resolve(info.jobDir) !== dirname(path)
        || info.logPath !== join(info.jobDir, 'output.log') || typeof info.runnerPath !== 'string'
        || typeof info.command !== 'string' || !Number.isSafeInteger(info.startedAt)
        || !['running', 'completed', 'failed', 'killed', 'unknown'].includes(info.status)
        || info.processToken !== undefined && typeof info.processToken !== 'string') throw new Error('Invalid background job identity.');
      // A foreground wait is the tool call's own work until promotion; a legacy attached job has no daemon-visible identity.
      if (info.executionMode === 'attached' || info.foreground !== undefined) return undefined;
      return {
        id: info.id, kind: info.executionMode === 'pty' ? 'pty' : 'detached', status: info.status,
        command: info.command, startedAt: info.startedAt, outputPath: info.logPath,
        ...(typeof info.cwd === 'string' && isAbsolute(info.cwd) && !info.cwd.includes('\0') && Buffer.byteLength(info.cwd) <= LIMITS.pathBytes ? { cwd: info.cwd } : {}),
        commandIdentity: [info.runnerPath, ...(info.processToken ? [info.processToken] : [])],
        ...(info.processToken ? { startIdentity: info.processToken } : {}),
        ...(typeof info.exitCode === 'number' && Number.isInteger(info.exitCode) ? { exitCode: info.exitCode } : {}),
        ...(info.notice === 'pending' ? { notice: 'pending' as const } : {}),
      };
    },
    async inspectDetached(runtime, id): Promise<DetachedProcessInspection> {
      const { job, verified } = await new BackgroundBashManager(runtime, { rootScopedStorage: true }).inspect(id);
      return {
        status: job.status.status, verified,
        ...(job.status.pid === undefined && job.meta.pid === undefined ? {} : { pid: job.status.pid ?? job.meta.pid }),
      };
    },
    async stopDetached(runtime, id, signal): Promise<void> {
      await new BackgroundBashManager(runtime, { rootScopedStorage: true }).stop(id, signal);
    },
  };
}
