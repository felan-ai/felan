import { createHash } from 'node:crypto';
import { DiagnosticTextSchema, PageRequestSchema, parseSchema, type HostBlocked, type OperationParams, type OperationResult, type WorkspaceAccess, type WorkspaceMethod } from '@felan-ai/session-protocol';
import { commandError } from './commands.js';
import { BoundedDaemonLogs } from './supervisor.js';
import { shutdownMessage, shutdownStack, shutdownText } from './shutdown-error.js';

const messages = {
  started: 'Daemon is ready.',
  stop_requested: 'Explicit daemon stop requested.',
  restart_requested: 'Explicit daemon restart requested.',
  drain_blocked: 'Daemon shutdown is blocked; ownership remains held.',
  drain_cancelled: 'Daemon drain did not finish because work is still active; the daemon keeps running. Use force to interrupt it.',
  releasing: 'Owned work settled; releasing daemon ownership.',
  hold_started: 'Daemon is idle and holds admission closed until a stop or restart arrives.',
  hold_expired: 'No stop or restart arrived while the daemon held admission; admission reopened.',
  ownership_lost: 'Daemon ownership was lost; admission is fenced.',
  startup_failed: 'Daemon startup could not complete.',
  legacy_warmup_failed: 'Pre-daemon session titles could not be read in the background; listings read them on request.',
} as const;
type Entry = OperationResult<'host.logs'>['entries'][number];
const blockedPrefix = 'Daemon shutdown failed at ';
const diagnosticPrefix = 'Daemon failure in ';
const workspaceOpeningPrefix = 'Opening workspace stream ';
const workspaceClosedPrefix = 'Closed workspace stream ';
const workspaceFailurePrefix = 'Workspace call ';
const workspacePrefixes = [workspaceOpeningPrefix, workspaceClosedPrefix, workspaceFailurePrefix];
const normalWorkspaceCloses = ['client_closed', 'socket_closed', 'cancelled', 'host_closed', 'viewer_idle', 'viewer_left', 'replaced'] as const;
export type WorkspaceCloseReason = typeof normalWorkspaceCloses[number] | 'transport_error' | 'resync_required' | 'invalid_message'
  | 'join_failed' | 'channel_lost' | 'traffic_limit' | 'acknowledgement_timeout' | 'queue_full' | 'send_failed';
type WorkspaceLocation = 'local' | 'remote';
export type WorkspaceLog = Pick<DaemonOperationalLog, 'workspaceOpening' | 'workspaceClosed' | 'workspaceFailure'>;

export class DaemonOperationalLog {
  constructor(private readonly sink: BoundedDaemonLogs, private readonly now: () => number = Date.now) {}

  record(event: keyof typeof messages): void {
    if (!Object.hasOwn(messages, event)) throw new Error('Unknown operational event.');
    const entry: Entry = { timestamp: this.now(), level: ['drain_blocked', 'ownership_lost', 'startup_failed'].includes(event) ? 'error' : event === 'drain_cancelled' || event === 'legacy_warmup_failed' ? 'warning' : 'info', message: messages[event] };
    this.sink.write('stdout', JSON.stringify(entry));
  }

  blocked(blocked: HostBlocked): void {
    const message = shutdownText(`${blockedPrefix}${blocked.step ?? 'settlement'}${blocked.session ? ` (session ${blocked.session})` : ''}: ${blocked.message}`, 2000);
    this.sink.write('stdout', JSON.stringify({ timestamp: this.now(), level: 'error', message } satisfies Entry));
  }

  failure(event: { scope: 'projection' | 'registry'; session?: string; error: unknown }): void {
    const message = shutdownText(`${diagnosticPrefix}${event.scope}${event.session ? ` (session ${event.session})` : ''}: ${shutdownMessage(event.error)} ${shutdownStack(event.error)}`, 2000);
    this.sink.write('stdout', JSON.stringify({ timestamp: this.now(), level: 'error', message } satisfies Entry));
  }

  workspaceOpening(session: string, access: WorkspaceAccess, location: WorkspaceLocation): void {
    this.tryWorkspaceEntry('info', `${workspaceOpeningPrefix}over the ${location} connection for session ${session} with ${access} access.`);
  }

  workspaceClosed(session: string, location: WorkspaceLocation, reason: WorkspaceCloseReason): void {
    const level = normalWorkspaceCloses.some(normal => normal === reason) ? 'info' : 'warning';
    this.tryWorkspaceEntry(level, `${workspaceClosedPrefix}over the ${location} connection for session ${session}: ${reason}.`);
  }

  workspaceFailure(method: WorkspaceMethod, code: 'unavailable'): void {
    this.tryWorkspaceEntry('error', `${workspaceFailurePrefix}${method} failed: ${code}.`);
  }

  private tryWorkspaceEntry(level: Entry['level'], message: string): void {
    try { this.sink.write('stdout', JSON.stringify({ timestamp: this.now(), level, message: shutdownText(message, 2000) } satisfies Entry)); }
    catch {}
  }

  page(input: OperationParams<'host.logs'>): OperationResult<'host.logs'> {
    const params = parseSchema(PageRequestSchema, input);
    const known = new Set<string>(Object.values(messages));
    const entries: Entry[] = [];
    for (const line of this.sink.read('stdout').split('\n')) {
      let value: unknown; try { value = JSON.parse(line); } catch { continue; }
      if (value === null || typeof value !== 'object') continue;
      const row = value as Partial<Entry>;
      if (!Number.isSafeInteger(row.timestamp) || row.timestamp! < 0 || !['info', 'warning', 'error'].includes(row.level ?? '')) continue;
      if (!known.has(row.message ?? '')) {
        if (typeof row.message !== 'string' || row.message.length > 2000) continue;
        if (!workspacePrefixes.some(prefix => row.message!.startsWith(prefix))
          && (row.level !== 'error' || ![blockedPrefix, diagnosticPrefix].some(prefix => row.message!.startsWith(prefix)))) continue;
        try { parseSchema(DiagnosticTextSchema, row.message); } catch { continue; }
        if (shutdownText(row.message, 2000) !== row.message) continue;
      }
      entries.push({ timestamp: row.timestamp!, level: row.level!, message: row.message! });
    }
    const generation = createHash('sha256').update(JSON.stringify(entries)).digest('hex');
    let offset = 0;
    if (params.cursor) {
      const match = /^([a-f0-9]{64}):(\d{1,6})$/.exec(params.cursor);
      if (!match || match[1] !== generation || Number(match[2]) > entries.length) throw commandError('resync_required');
      offset = Number(match[2]);
    }
    const result = entries.slice(offset, offset + (params.limit ?? 64));
    const next = offset + result.length;
    return { entries: result, ...(next < entries.length ? { cursor: `${generation}:${next}` } : {}) };
  }
}
