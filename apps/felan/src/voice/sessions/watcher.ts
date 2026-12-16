import { readMessageDisplay, type Message, type SessionSnapshot } from '@felan-ai/session-protocol';
import type { VoiceAnnouncement, VoiceProgress, VoiceSessionSummary } from '../contracts.js';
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
    this.previous.set(snapshot.session, { run: { id, state: 'running' }, excludeAssistant: latestAssistant(snapshot)?.entryId,
      errorNotice: hasRunError(snapshot) });
  }

  keep(session: string): boolean {
    const live = this.attachments.read(session);
    const prior = this.previous.get(session);
    // Keep an observed run until the next sample can read its result, even if it already settled.
    return (live !== undefined && (active(live.run) || pendingQuestions(live).length > 0)) || (prior !== undefined && active(prior.run));
  }

  async poll(focus: string | undefined, signal: AbortSignal): Promise<{ sessions: VoiceSessionSummary[]; announcements: VoiceAnnouncement[]; progress: VoiceProgress[] }> {
    const rows = new Map((await listRecent(this.client, 2, signal)).map(row => [row.session, row]));
    const snapshots = new Map<string, SessionSnapshot>();
    for (const id of this.attachments.ids()) {
      const live = this.attachments.read(id);
      if (live) snapshots.set(id, live);
      if (live && !rows.has(id)) rows.set(id, { ...live, lastActivity: 0 });
    }

    const liveAtLeast = (row: ListedSession) => {
      const snapshot = snapshots.get(row.session);
      return snapshot && snapshot.revision >= row.revision ? snapshot : undefined;
    };
    for (const id of this.attachments.ids()) {
      const row = rows.get(id);
      const live = row && liveAtLeast(row);
      // Copy the settled snapshot before releasing it so short-lived work still has a result.
      if ((!row || !active(row.run)) && !(live && (active(live.run) || pendingQuestions(live).length))) await this.attachments.detach(id);
    }

    const candidates = [...rows.values()].filter(row => active(row.run) && !snapshots.has(row.session));
    candidates.sort((a, b) => Number(b.session === focus) - Number(a.session === focus));
    let slots = MAX_ATTACHMENTS - this.attachments.ids().length;
    for (const row of candidates) {
      signal.throwIfAborted();
      if (slots-- <= 0) break;
      try { snapshots.set(row.session, await this.attachments.attach(row.session)); }
      catch { /* The list can race session closure or reconnect. */ }
    }

    signal.throwIfAborted();
    const sessions: VoiceSessionSummary[] = [];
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
      const title = sessionTitle(live?.title ?? row.title);
      sessions.push(summarize(row, live));
      for (const question of pendingQuestions(live)) {
        if (question.createdAt <= this.startedAt) continue;
        emit({ id: `${session}:question:${question.id}`, session, title, kind: 'question', text: questionText(question) });
      }

      const previous = this.previous.get(session);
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
          progress.push({ id, session, text });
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
        emit({ id: `${session}:run:${run.id ?? prior.run.id ?? live?.revision ?? row.revision}`, session, title,
          kind: failed ? 'failed' : 'finished', text: result ? `${outcome} ${result}` : outcome });
      }
      if (active(run)) next.set(session, { run, ...(run.id === previous?.run.id ? { excludeAssistant: previous?.excludeAssistant } : {}),
        errorNotice: run.id === previous?.run.id ? previous?.errorNotice ?? hasRunError(live) : hasRunError(live) });
    }
    this.previous = next;
    this.sampled = true;

    for (const id of this.attachments.ids()) if (!this.keep(id)) await this.attachments.detach(id);
    return { sessions, announcements, progress };
  }
}
