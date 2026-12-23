import { readMessageDisplay, type Message, type SessionSnapshot } from '@felan-ai/session-protocol';
import { voiceSessionRef, sameVoiceSession, voiceSessionKey, type VoiceAnnouncement, type VoiceProgress, type VoiceSession, type VoiceSessionRef } from '../contracts.js';
import { MAX_ATTACHMENTS, pendingQuestions, summarize, voiceState, type Attachments, type ListedSession, type SessionList } from './client.js';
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
  /** Set for a run that voice started on another device, until a snapshot shows the run. */
  awaitedUntil?: number | undefined;
}

// Felan confirms a command before its stored copy of the session has the run. With the live channel blocked, the copy is read
// again only every 30 seconds.
const AWAITED_RUN_MS = 60_000;
// How long voice waits for the snapshot of a session it holds, after Felan's list says that the session's run has ended.
const UNREAD_MS = 60_000;

function hasRunError(snapshot: SessionSnapshot | undefined): boolean | undefined {
  return snapshot?.presentation.some(item => item.kind === 'notification' && item.id === 'run-error' && item.level === 'error');
}

export class SessionWatcher {
  private previous = new Map<string, ObservedRun>();
  private readonly announced = new Set<string>();
  private readonly relayed = new Set<string>();
  /** When Felan's list first reported the end of a run in a session that voice holds without a snapshot. */
  private readonly unread = new Map<string, number>();
  private startedAt = 0;
  private sampled = false;

  constructor(private readonly list: SessionList, private readonly attachments: Attachments) {}

  reset(): void { this.previous.clear(); this.unread.clear(); this.startedAt = Date.now(); this.sampled = false; }

  delivered(id: string): void { this.announced.add(id); }

  runStarted(snapshot: SessionSnapshot, id: string, otherDevice = false): void {
    this.previous.set(voiceSessionKey(voiceSessionRef(snapshot.session)), { run: { id, state: 'running' }, excludeAssistant: latestAssistant(snapshot)?.entryId,
      errorNotice: hasRunError(snapshot), ...(otherDevice ? { awaitedUntil: Date.now() + AWAITED_RUN_MS } : {}) });
  }

  /**
   * A run that voice started on another device and that the newest known state of the session does not show yet. That state
   * reads as idle, which is neither the run's end nor a reason to stop following the session.
   */
  private unseen(key: string, run: SessionSnapshot['run']): (ObservedRun & { awaitedUntil: number }) | undefined {
    const started = this.previous.get(key);
    return started?.awaitedUntil !== undefined && !active(run) && run.id !== started.run.id ? { ...started, awaitedUntil: started.awaitedUntil } : undefined;
  }

  keep(ref: VoiceSessionRef): boolean {
    const live = this.attachments.read(ref);
    const prior = this.previous.get(voiceSessionKey(ref));
    // Keep an observed run until the next sample can read its result, even if it already settled.
    return (live !== undefined && (active(live.run) || pendingQuestions(live).length > 0)) || (prior !== undefined && active(prior.run));
  }

  async poll(focus: VoiceSessionRef | undefined, signal: AbortSignal): Promise<{ sessions: VoiceSession[]; announcements: VoiceAnnouncement[]; progress: VoiceProgress[] }> {
    const rows = new Map<string, ListedSession>((await this.list.recent(2, signal)).map(row => [voiceSessionKey(voiceSessionRef(row.session)), row]));
    this.attachments.prune();
    const snapshots = new Map<string, SessionSnapshot>();
    const pending = new Set<string>();
    for (const ref of this.attachments.refs()) {
      const key = voiceSessionKey(ref);
      const live = this.attachments.read(ref);
      if (live) snapshots.set(key, live);
      if (live && !rows.has(key)) rows.set(key, { ...live, lastActivity: 0 });
      if (!live && (this.attachments.isOpening(ref) || this.attachments.otherDevice(ref))) pending.add(key);
    }
    for (const key of this.unread.keys()) if (!pending.has(key)) this.unread.delete(key);
    // A session elsewhere that is opening or reconnecting has a result on its way. Felan's list says only that the run ended,
    // not how, so the list does not end the run until that result had time to arrive.
    const resultPending = (key: string, run: SessionSnapshot['run']): boolean => {
      const started = this.previous.get(key);
      if (!pending.has(key) || !started || !active(started.run) || active(run)) return false;
      const since = this.unread.get(key) ?? Date.now();
      this.unread.set(key, since);
      return Date.now() - since < UNREAD_MS;
    };

    const liveAtLeast = (row: ListedSession) => {
      const snapshot = snapshots.get(voiceSessionKey(voiceSessionRef(row.session)));
      return snapshot && snapshot.revision >= row.revision ? snapshot : undefined;
    };
    for (const ref of this.attachments.refs()) {
      const key = voiceSessionKey(ref);
      const row = rows.get(key);
      const live = row && liveAtLeast(row);
      const idle = !row || !active(row.run);
      // Copy the settled snapshot before releasing it so short-lived work still has a result.
      const unseen = this.unseen(key, live?.run ?? row?.run ?? { state: 'idle' });
      if (idle && !(live && (active(live.run) || pendingQuestions(live).length)) && !(unseen && Date.now() < unseen.awaitedUntil)
        && !resultPending(key, row?.run ?? { state: 'idle' })) {
        await this.attachments.detach(ref);
      }
    }

    const candidates = [...rows.values()].filter(row => {
      const ref = voiceSessionRef(row.session);
      return active(row.run) && !snapshots.has(voiceSessionKey(ref)) && !this.attachments.isOpening(ref) && this.list.canOpen(row.session);
    });
    // The focused session comes first, then this device's sessions. A session elsewhere never takes the place of a local one.
    const rank = (row: ListedSession) => sameVoiceSession(voiceSessionRef(row.session), focus) ? 0 : row.device ? 2 : 1;
    candidates.sort((a, b) => rank(a) - rank(b));
    let slots = MAX_ATTACHMENTS - this.attachments.refs().length;
    for (const row of candidates) {
      signal.throwIfAborted();
      const ref = voiceSessionRef(row.session);
      if (slots <= 0) {
        // The focused session ranks first even when it is elsewhere, so the local ones after it still get their turn.
        if (row.device) continue;
        const elsewhere = this.attachments.refs().find(held => this.attachments.otherDevice(held) && !sameVoiceSession(held, focus));
        if (!elsewhere) break;
        await this.attachments.detach(elsewhere);
        snapshots.delete(voiceSessionKey(elsewhere));
        slots++;
      }
      slots--;
      if (row.device) {
        // An open through Felan can take seconds, and this poll runs in the queue that every voice tool waits in. The open runs
        // beside it, and a later poll reads the snapshot. A failed one costs a request, so it is not repeated on every poll.
        void this.attachments.attach(ref).catch(() => this.list.failedToOpen(row.session));
        continue;
      }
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
      if (live) this.list.observe(live);
      const run = live?.run ?? row.run;
      const session = row.session;
      const ref = voiceSessionRef(session);
      const key = voiceSessionKey(ref);
      const title = sessionTitle(live?.title ?? row.title);
      sessions.push(summarize(row, live));
      for (const question of pendingQuestions(live)) {
        if (question.createdAt <= this.startedAt) continue;
        emit({ id: `${session}:question:${question.id}`, ref, title, kind: 'question', text: questionText(question) });
      }

      const unseen = this.unseen(key, run);
      if (unseen && Date.now() < unseen.awaitedUntil) { next.set(key, unseen); continue; }
      // A run that no snapshot showed in time has an unknown end, so nothing is announced for it.
      const previous = unseen ? undefined : this.previous.get(key);
      if (previous && resultPending(key, run)) { next.set(key, previous); continue; }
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
        // Felan's list has no run ID and no revision. Its time of last activity tells one run of a session from the next.
        emit({ id: `${session}:run:${run.id ?? prior.run.id ?? live?.revision ?? (row.device ? row.lastActivity : row.revision)}`, ref, title,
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
