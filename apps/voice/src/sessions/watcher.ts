import { readMessageDisplay, type Message, type SessionSnapshot } from '@felan-ai/session-protocol';
import { localVoiceSession, sameVoiceSession, voiceSessionKey, type VoiceAnnouncement, type VoiceProgress, type VoiceSession, type VoiceSessionRef } from '../contracts.js';
import { listRecent, MAX_ATTACHMENTS, pendingQuestions, summarize, voiceState, type Attachments, type ListedSession, type VoiceSessionClient } from './client.js';
import { messageText, questionText, sessionTitle } from './text.js';

const active = (run: SessionSnapshot['run']) => voiceState(run) !== 'idle';

function latestAssistant(snapshot: SessionSnapshot | undefined): Message | undefined {
  const entries = snapshot?.history.entries ?? [];
  for (let i = entries.length - 1; i >= 0; i--) {
    const message = entries[i]!;
    if (message.role === 'assistant') return message;
    if (message.role === 'user') break;
  }
  return undefined;
}

function stopReason(message: Message | undefined) {
  try {
    const display = readMessageDisplay(message?.details);
    return display?.kind === 'assistant' ? display.stopReason : undefined;
  } catch { return undefined; }
}

interface ObservedRun {
  run: SessionSnapshot['run'];
  excludeAssistant?: string | undefined;
  errorNotice?: boolean | undefined;
}

function hasRunError(snapshot: SessionSnapshot | undefined): boolean | undefined {
  return snapshot?.presentation.some(item => item.kind === 'notification' && item.id === 'run-error' && item.level === 'error');
}

export class SessionWatcher {
  private previous = new Map<string, ObservedRun>();
  private readonly announced = new Set<string>();
  private readonly relayed = new Set<string>();
  private startedAt = 0;
  private sampled = false;

  constructor(private readonly client: VoiceSessionClient, private readonly attachments: Attachments) {}

  reset(): void { this.previous.clear(); this.startedAt = Date.now(); this.sampled = false; }

  delivered(id: string): void { this.announced.add(id); }

  runStarted(snapshot: SessionSnapshot, id: string): void {
    this.previous.set(voiceSessionKey(localVoiceSession(snapshot.session)), { run: { id, state: 'running' }, excludeAssistant: latestAssistant(snapshot)?.entryId,
      errorNotice: hasRunError(snapshot) });
  }

  keep(ref: VoiceSessionRef): boolean {
    const live = this.attachments.read(ref);
    const prior = this.previous.get(voiceSessionKey(ref));
    // Keep an observed run until the next sample can read its result, even if it already settled.
    return (live !== undefined && (active(live.run) || pendingQuestions(live).length > 0)) || (prior !== undefined && active(prior.run));
  }

  async poll(focus: VoiceSessionRef | undefined, signal: AbortSignal): Promise<{ sessions: VoiceSession[]; announcements: VoiceAnnouncement[]; progress: VoiceProgress[] }> {
    const rows = new Map((await listRecent(this.client, 2, signal)).map(row => [voiceSessionKey(localVoiceSession(row.session)), row]));
    const snapshots = new Map<string, SessionSnapshot>();
    for (const ref of this.attachments.refs()) {
      const key = voiceSessionKey(ref);
      const live = this.attachments.read(ref);
      if (live) snapshots.set(key, live);
      if (live && !rows.has(key)) rows.set(key, { ...live, lastActivity: 0 });
    }

    const liveAtLeast = (row: ListedSession) => {
      const snapshot = snapshots.get(voiceSessionKey(localVoiceSession(row.session)));
      return snapshot && snapshot.revision >= row.revision ? snapshot : undefined;
    };
    for (const ref of this.attachments.refs()) {
      const row = rows.get(voiceSessionKey(ref));
      const live = row && liveAtLeast(row);
      // Copy the settled snapshot before releasing it so short-lived work still has a result.
      if ((!row || !active(row.run)) && !(live && (active(live.run) || pendingQuestions(live).length))) await this.attachments.detach(ref);
    }

    const candidates = [...rows.values()].filter(row => active(row.run) && !snapshots.has(voiceSessionKey(localVoiceSession(row.session))));
    candidates.sort((a, b) => Number(sameVoiceSession(localVoiceSession(b.session), focus)) - Number(sameVoiceSession(localVoiceSession(a.session), focus)));
    let slots = MAX_ATTACHMENTS - this.attachments.refs().length;
    for (const row of candidates) {
      signal.throwIfAborted();
      if (slots-- <= 0) break;
      const ref = localVoiceSession(row.session);
      try { snapshots.set(voiceSessionKey(ref), await this.attachments.attach(ref)); }
      catch { /* The list can race session closure or reconnect. */ }
    }

    signal.throwIfAborted();
    const sessions: VoiceSession[] = [];
    const announcements: VoiceAnnouncement[] = [];
    const progress: VoiceProgress[] = [];
    const emit = (announcement: VoiceAnnouncement) => {
      if (this.announced.has(announcement.id)) return;
      this.announced.add(announcement.id);
      announcements.push(announcement);
    };
    const next = new Map<string, ObservedRun>();
    for (const row of rows.values()) {
      const live = liveAtLeast(row);
      const run = live?.run ?? row.run;
      const session = row.session;
      const ref = localVoiceSession(session);
      const key = voiceSessionKey(ref);
      const title = sessionTitle(live?.title ?? row.title);
      sessions.push(summarize(row, live));
      for (const question of pendingQuestions(live)) {
        if (question.createdAt <= this.startedAt) continue;
        emit({ id: `${session}:question:${question.id}`, ref, title, kind: 'question', text: questionText(question) });
      }

      const previous = this.previous.get(key);
      if (live && active(live.run)) {
        for (let i = live.history.entries.length - 1; i >= 0; i--) {
          const message = live.history.entries[i]!;
          if (message.role === 'user') break;
          if (message.role !== 'assistant' || message.entryId === previous?.excludeAssistant || stopReason(message) !== 'toolUse') continue;
          const id = `${session}:progress:${message.entryId}`;
          if (this.relayed.has(id)) break;
          const text = messageText(message, 400);
          if (!text) continue;
          this.relayed.add(id);
          if (this.relayed.size > 512) this.relayed.delete(this.relayed.values().next().value!);
          progress.push({ id, ref, text });
          break;
        }
      }
      const prior = previous && active(previous.run) ? previous : this.sampled && active(row.run) ? { run: row.run } : undefined;
      if (prior && !active(run) && (!prior.run.id || !run.id || run.id === prior.run.id)) {
        const assistant = latestAssistant(live);
        const current = assistant?.entryId === prior.excludeAssistant ? undefined : assistant;
        const reason = stopReason(current);
        const stopped = run.state === 'interrupted' || prior.run.state === 'cancelling' || reason === 'aborted';
        const failed = stopped || reason === 'error' || reason === 'length' || (hasRunError(live) === true && prior.errorNotice === false);
        const outcome = stopped ? 'Run interrupted.' : reason === 'length' ? 'Model response was cut short.' : failed ? 'Run failed.' : 'Run finished.';
        const result = current ? messageText(current, 600) : '';
        emit({ id: `${session}:run:${run.id ?? prior.run.id ?? live?.revision ?? row.revision}`, ref, title,
          kind: failed ? 'failed' : 'finished', text: result ? `${outcome} ${result}` : outcome });
      }
      if (active(run)) next.set(key, { run, ...(run.id === previous?.run.id ? { excludeAssistant: previous?.excludeAssistant } : {}),
        errorNotice: run.id === previous?.run.id ? previous?.errorNotice ?? hasRunError(live) : hasRunError(live) });
    }
    this.previous = next;
    this.sampled = true;

    for (const ref of this.attachments.refs()) if (!this.keep(ref)) await this.attachments.detach(ref);
    return { sessions, announcements, progress };
  }
}
