import type { ClientSessionSummary, OperationParams, ResponseFor, SessionSnapshot, Interaction } from '@felan-ai/session-protocol';
import { voiceSessionKey, voiceSessionRef, type VoiceSession, type VoiceSessionRef, type VoiceSessionState } from '../contracts.js';
import { excerpt, questionText, sessionTitle } from './text.js';

type VoiceOperation = 'sessions.list' | 'sessions.create' | 'session.rename' | 'session.history' |
  'prompt' | 'steer' | 'follow_up' | 'interaction.answer' | 'cancel' | 'set_model';

/** Set on the attachment of a session that runs on another device. The client reads it from Felan's stored copy. */
export interface OtherDevice {
  readonly readOnly?: 'offline' | 'revoked' | 'needs_update' | 'not_shared' | 'closed' | undefined;
}

export interface VoiceSessionClient {
  request<O extends VoiceOperation>(op: O, params: OperationParams<O>, options?: { session?: string }): Promise<ResponseFor<O>>;
  /** Attaches a session by its ID, on this device or on another one. */
  attach(session: string): Promise<ResponseFor<'attach'>>;
  detach(session: string): Promise<ResponseFor<'detach'>>;
  readAttachment(session: string): {
    readonly state: { readonly status: string; readonly snapshot?: SessionSnapshot | undefined };
    readonly stored?: OtherDevice | undefined;
  } | undefined;
  /** Whether this device's daemon keeps the context of a prompt. A host that cannot tell leaves this out. */
  keepsPromptContext?(): boolean;
  /** Recent sessions on the user's other devices. A host that cannot reach them leaves this out. */
  otherDeviceSessions?(): Promise<readonly ClientSessionSummary[]>;
}

type LocalSession = Extract<ResponseFor<'sessions.list'>, { outcome: 'accepted' }>['result']['entries'][number];

export interface ListedSession extends Pick<LocalSession, 'session' | 'title' | 'run' | 'revision' | 'lastActivity'> {
  /** An absolute path on this device. Felan's list has only a short folder name for a session on another device. */
  readonly cwd: string;
  readonly preview?: string | undefined;
  /** The name of the device that runs the session, when it is not this one. */
  readonly device?: string;
}

export class ToolError extends Error {
  constructor(message: string, readonly data?: { choices?: readonly string[]; candidates?: readonly string[]; session_id?: string }) {
    super(message);
  }
}

export function accepted<T>(reply: { outcome: 'accepted'; result: T } | { outcome: 'rejected' | 'indeterminate'; error: { message: string } }): T {
  if (reply.outcome === 'accepted') return reply.result;
  throw new ToolError(excerpt(reply.error.message, 240) || 'Daemon request failed.');
}

export function voiceState(run: SessionSnapshot['run']): VoiceSessionState {
  if (run.state === 'waiting') return 'waiting';
  return run.state === 'running' || run.state === 'cancelling' ? 'working' : 'idle';
}

export function pendingQuestions(snapshot?: SessionSnapshot): Interaction[] {
  return snapshot?.interactions.filter(item => item.scope.kind === 'session' && item.scope.session === snapshot.session
    && (item.state === 'waiting' || item.state === 'deferred')) ?? [];
}

export function summarize(entry: ListedSession, snapshot?: SessionSnapshot): VoiceSession {
  const [question, other] = pendingQuestions(snapshot);
  const state = question ? 'waiting' : voiceState(snapshot?.run ?? entry.run);
  const detail = question ? other ? 'Multiple questions are waiting. Open Felan to answer them.' : excerpt(questionText(question), 180)
    : state === 'waiting' ? 'Waiting for input.' : entry.run.state === 'interrupted' ? 'Run interrupted.' : excerpt(entry.preview, 160);
  return { ref: voiceSessionRef(entry.session), title: sessionTitle(snapshot?.title ?? entry.title), state, ...(detail ? { detail } : {}),
    ...(entry.device ? { device: entry.device } : {}) };
}

// The daemon's list costs one local request. Felan's list is a request to its API, so it is read far less often.
const OTHER_DEVICES_INTERVAL = 15_000;

export class SessionList {
  private others: ListedSession[] = [];
  private othersReadAt = Number.NEGATIVE_INFINITY;
  private readingOthers = false;
  private readonly unopened = new Set<string>();
  private elsewhere = new Set<string>();

  constructor(private readonly client: VoiceSessionClient, private readonly now: () => number) {}

  async recent(pageCount: number, signal: AbortSignal): Promise<ListedSession[]> {
    this.refreshOthers();
    const entries = new Map<string, ListedSession>();
    const cursors = new Set<string>();
    let cursor: string | undefined;
    for (let page = 0; page < pageCount; page++) {
      signal.throwIfAborted();
      const result = accepted(await this.client.request('sessions.list', { limit: 50, ...(cursor ? { cursor } : {}) }));
      signal.throwIfAborted();
      // Subagent sessions belong to their parent's run; voice reports only top-level sessions.
      for (const entry of result.entries) {
        const key = voiceSessionKey(voiceSessionRef(entry.session));
        if (!entry.parent && !entries.has(key)) entries.set(key, entry);
      }
      cursor = result.cursor;
      if (!cursor || cursors.has(cursor)) break;
      cursors.add(cursor);
    }
    // Felan also lists the sessions that this device shares, and the daemon's entry for one of them wins.
    const elsewhere = new Set<string>();
    for (const entry of this.others) {
      const key = voiceSessionKey(voiceSessionRef(entry.session));
      if (entries.has(key)) continue;
      entries.set(key, entry);
      elsewhere.add(entry.session);
    }
    this.elsewhere = elsewhere;
    return [...entries.values()].sort((a, b) => b.lastActivity - a.lastActivity || a.session.localeCompare(b.session));
  }

  /** A live snapshot is newer than Felan's list. Without this, a finished run would look active until the next read. */
  observe(snapshot: SessionSnapshot): void {
    this.others = this.others.map(entry => entry.session === snapshot.session ? { ...entry, run: snapshot.run, title: snapshot.title } : entry);
  }

  /** A session on another device that failed to open is not tried again until Felan's list is read again. */
  failedToOpen(session: string): void { this.unopened.add(session); }
  canOpen(session: string): boolean { return !this.unopened.has(session); }

  /** True for a session that the latest list had from Felan and not from the daemon. */
  onOtherDevice(session: string): boolean { return this.elsewhere.has(session); }

  /** Runs beside the caller. Voice does its session work in one queue, and a slow reply from Felan must not hold up this device's sessions. */
  private refreshOthers(): void {
    if (!this.client.otherDeviceSessions || this.readingOthers || this.now() - this.othersReadAt < OTHER_DEVICES_INTERVAL) return;
    this.othersReadAt = this.now();
    this.readingOthers = true;
    void this.client.otherDeviceSessions().then(sessions => {
      this.others = sessions.map(({ session, title, directory, runState, lastActivity, updatedAt, host }) => ({
        session, title, cwd: directory, run: { state: runState }, revision: 0, lastActivity: lastActivity ?? updatedAt, device: host.name,
      }));
      this.unopened.clear();
    }, () => {
      // The last list stays. Without its rows, a run that ends while Felan cannot be reached would never be announced.
    }).finally(() => { this.readingOthers = false; });
  }
}

export const MAX_ATTACHMENTS = 8;

export class Attachments {
  private readonly owned = new Map<string, VoiceSessionRef>();
  private readonly opening = new Map<string, Promise<SessionSnapshot>>();

  constructor(private readonly client: VoiceSessionClient) {}

  refs(): VoiceSessionRef[] { return [...this.owned.values()]; }

  read(ref: VoiceSessionRef): SessionSnapshot | undefined {
    const state = this.client.readAttachment(ref.session)?.state;
    return state?.status === 'live' ? state.snapshot : undefined;
  }

  /** Defined for an attached session that runs on another device. */
  otherDevice(ref: VoiceSessionRef): OtherDevice | undefined {
    return this.client.readAttachment(ref.session)?.stored;
  }

  isOpening(ref: VoiceSessionRef): boolean { return this.opening.has(voiceSessionKey(ref)); }

  /** Forgets the sessions whose attachment the client has dropped, as it does when the account changes. They would keep their slots. */
  prune(): void {
    for (const [key, ref] of this.owned) if (!this.opening.has(key) && !this.client.readAttachment(ref.session)) this.owned.delete(key);
  }

  /** A session has one open at a time. A caller that needs a session the watcher is still opening waits for that open. */
  attach(ref: VoiceSessionRef): Promise<SessionSnapshot> {
    const key = voiceSessionKey(ref);
    const pending = this.opening.get(key);
    if (pending) return pending;
    const work: Promise<SessionSnapshot> = this.open(ref, key).finally(() => { if (this.opening.get(key) === work) this.opening.delete(key); });
    this.opening.set(key, work);
    return work;
  }

  private async open(ref: VoiceSessionRef, key: string): Promise<SessionSnapshot> {
    const { session } = ref;
    const existing = this.client.readAttachment(session);
    if (existing?.state.status === 'live' && existing.state.snapshot) return existing.state.snapshot;
    // The daemon's client reattaches a blocked session when it reconnects. A stored session stays blocked until it is opened again.
    if (existing?.stored && existing.state.status === 'blocked' && this.owned.has(key)) await this.detach(ref);
    else if (existing) throw new ToolError('Session connection is recovering. Try again once it reconnects.');
    this.owned.delete(key);
    if (this.owned.size >= MAX_ATTACHMENTS) await this.detach(this.refs()[0]!);
    this.owned.set(key, ref);
    let snapshot: SessionSnapshot;
    try { ({ snapshot } = accepted(await this.client.attach(session))); }
    catch (error) { await this.detach(ref); throw error; }
    if (this.owned.has(key)) return snapshot;
    // A detach during the open found no attachment to end, so the one that now exists has no owner.
    try { await this.client.detach(session); } catch { /* The transport may already be gone. */ }
    throw new ToolError('The session was released while it opened. Try again.');
  }

  async detach(ref: VoiceSessionRef): Promise<void> {
    const { session } = ref;
    if (this.owned.delete(voiceSessionKey(ref)) && this.client.readAttachment(session)) {
      try { await this.client.detach(session); } catch { /* The transport may already be gone. */ }
    }
  }
}
