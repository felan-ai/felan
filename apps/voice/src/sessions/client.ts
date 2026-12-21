import type { OperationParams, ResponseFor, SessionSnapshot, Interaction } from '@felan-ai/session-protocol';
import { LOCAL_HOST, localVoiceSession, voiceSessionKey, type VoiceSession, type VoiceSessionRef, type VoiceSessionState } from '../contracts.js';
import { excerpt, questionText, sessionTitle } from './text.js';

type VoiceOperation = 'sessions.list' | 'sessions.create' | 'session.rename' | 'session.history' |
  'prompt' | 'steer' | 'follow_up' | 'interaction.answer' | 'cancel' | 'set_model';

export interface VoiceSessionClient {
  request<O extends VoiceOperation>(op: O, params: OperationParams<O>, options?: { session?: string }): Promise<ResponseFor<O>>;
  attach(session: string): Promise<ResponseFor<'attach'>>;
  detach(session: string): Promise<ResponseFor<'detach'>>;
  readAttachment(session: string): { readonly state: { readonly status: string; readonly snapshot?: SessionSnapshot | undefined } } | undefined;
}

export type ListedSession = Extract<ResponseFor<'sessions.list'>, { outcome: 'accepted' }>['result']['entries'][number];

export class ToolError extends Error {
  constructor(message: string, readonly data?: { choices?: readonly string[]; candidates?: readonly string[]; session_id?: string }) {
    super(message);
  }
}

export function localSessionId(ref: VoiceSessionRef): string {
  if (ref.host !== LOCAL_HOST) throw new ToolError('Only local sessions are available.');
  return ref.session;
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
  return { ref: localVoiceSession(entry.session), title: sessionTitle(snapshot?.title ?? entry.title), state, ...(detail ? { detail } : {}) };
}

export async function listRecent(client: VoiceSessionClient, pageCount: number, signal: AbortSignal): Promise<ListedSession[]> {
  const entries = new Map<string, ListedSession>();
  const cursors = new Set<string>();
  let cursor: string | undefined;
  for (let page = 0; page < pageCount; page++) {
    signal.throwIfAborted();
    const result = accepted(await client.request('sessions.list', { limit: 50, ...(cursor ? { cursor } : {}) }));
    signal.throwIfAborted();
    // Subagent sessions belong to their parent's run; voice reports only top-level sessions.
    for (const entry of result.entries) {
      const key = voiceSessionKey(localVoiceSession(entry.session));
      if (!entry.parent && !entries.has(key)) entries.set(key, entry);
    }
    cursor = result.cursor;
    if (!cursor || cursors.has(cursor)) break;
    cursors.add(cursor);
  }
  return [...entries.values()].sort((a, b) => b.lastActivity - a.lastActivity || a.session.localeCompare(b.session));
}

export const MAX_ATTACHMENTS = 8;

export class Attachments {
  private readonly owned = new Map<string, VoiceSessionRef>();

  constructor(private readonly client: VoiceSessionClient) {}

  refs(): VoiceSessionRef[] { return [...this.owned.values()]; }

  read(ref: VoiceSessionRef): SessionSnapshot | undefined {
    const state = this.client.readAttachment(localSessionId(ref))?.state;
    return state?.status === 'live' ? state.snapshot : undefined;
  }

  async attach(ref: VoiceSessionRef): Promise<SessionSnapshot> {
    const session = localSessionId(ref);
    const key = voiceSessionKey(ref);
    const existing = this.client.readAttachment(session);
    if (existing?.state.status === 'live' && existing.state.snapshot) return existing.state.snapshot;
    if (existing) throw new ToolError('Session connection is recovering. Try again once it reconnects.');
    this.owned.delete(key);
    if (this.owned.size >= MAX_ATTACHMENTS) await this.detach(this.refs()[0]!);
    this.owned.set(key, ref);
    try { return accepted(await this.client.attach(session)).snapshot; }
    catch (error) { await this.detach(ref); throw error; }
  }

  async detach(ref: VoiceSessionRef): Promise<void> {
    const session = localSessionId(ref);
    if (this.owned.delete(voiceSessionKey(ref)) && this.client.readAttachment(session)) {
      try { await this.client.detach(session); } catch { /* The transport may already be gone. */ }
    }
  }
}
