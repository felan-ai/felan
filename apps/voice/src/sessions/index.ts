import type { OperationParams } from '@felan-ai/session-protocol';
import { sameVoiceSession, type VoiceAnnouncement, type VoiceProgress, type VoiceSessionRef, type VoiceSessions, type VoiceSession } from '../contracts.js';
import { Attachments, SessionList, ToolError, type VoiceSessionClient } from './client.js';
import { executeTool, readFocusContext, tools } from './tools.js';
import { SessionWatcher } from './watcher.js';

// Daemon eligibility is additive across attachments. Do not opt voice into setup or approval kinds.
export const VOICE_INTERACTION_KINDS = ['select', 'confirm', 'input', 'form'] as const satisfies readonly OperationParams<'hello'>['interactionKinds'][number][];

export interface VoiceSessionsOptions {
  readonly client: VoiceSessionClient;
  readonly cwd: string;
  readonly focus?: VoiceSessionRef;
  readonly now?: () => number;
}

const POLL_INTERVAL = 2_500;

export function createVoiceSessions(options: VoiceSessionsOptions): VoiceSessions {
  const { client, cwd, now = Date.now } = options;
  const attachments = new Attachments(client);
  const list = new SessionList(client, now);
  const watcher = new SessionWatcher(list, attachments);
  const fullFraming = new Map<string, number>();
  const questionReads = new Map<string, string>();
  let focus = options.focus;
  let summaries: readonly VoiceSession[] = [];
  let lifetime: AbortController | undefined;
  let starting: Promise<void> | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let lane: Promise<unknown> = Promise.resolve();
  const changes = new Set<() => void>();
  const announcements = new Set<(announcement: VoiceAnnouncement) => void>();
  const progress = new Set<(progress: VoiceProgress) => void>();

  function serialize<T>(work: () => Promise<T>): Promise<T> {
    const result = lane.then(work);
    lane = result.catch(() => {});
    return result;
  }

  function changed(): void {
    for (const listener of changes) { try { listener(); } catch { /* Observers cannot interrupt session operations. */ } }
  }

  function setFocus(ref: VoiceSessionRef | undefined): void {
    if (sameVoiceSession(ref, focus)) return;
    focus = ref;
    changed();
  }

  async function poll(controller: AbortController): Promise<void> {
    const { signal } = controller;
    try {
      signal.throwIfAborted();
      const update = await watcher.poll(focus, signal);
      signal.throwIfAborted();
      if (JSON.stringify(summaries) !== JSON.stringify(update.sessions)) {
        summaries = update.sessions;
        changed();
      }
      for (const item of update.progress) for (const listener of progress) {
        if (signal.aborted) return;
        try { listener(item); } catch { /* Other observers still need the progress. */ }
      }
      for (const announcement of update.announcements) for (const listener of announcements) {
        if (signal.aborted) return;
        try { listener(announcement); } catch { /* Other observers still need the announcement. */ }
      }
    } catch { /* Preserve the last successful sample through daemon disconnects. */ }
    finally {
      if (!signal.aborted) {
        timer = setTimeout(() => { void serialize(() => poll(controller)); }, POLL_INTERVAL);
      }
    }
  }

  return {
    tools,
    focus: () => focus,
    focusContext(signal) {
      return serialize(async () => {
        try {
          signal.throwIfAborted();
          if (!focus) return undefined;
          const snapshot = await attachments.attach(focus);
          signal.throwIfAborted();
          return await readFocusContext(client, snapshot, attachments.otherDevice(focus) !== undefined, signal);
        } finally {
          for (const ref of attachments.refs()) if (!lifetime || !watcher.keep(ref)) await attachments.detach(ref);
        }
      }).then(context => signal.aborted ? undefined : context, () => undefined);
    },
    setFocus,
    snapshot: () => summaries,
    onChange(listener) { changes.add(listener); return () => { changes.delete(listener); }; },
    onAnnouncement(listener) { announcements.add(listener); return () => { announcements.delete(listener); }; },
    onProgress(listener) { progress.add(listener); return () => { progress.delete(listener); }; },
    delivered: id => watcher.delivered(id),
    execute(call, signal, transcript) {
      return serialize(async () => {
        try {
          const result = await executeTool({ client, cwd, attachments, list, fullFraming, questionReads, now, transcript, focus: () => focus, setFocus,
            runStarted: (snapshot, runId, otherDevice) => { if (lifetime) watcher.runStarted(snapshot, runId, otherDevice); } }, call, signal);
          return JSON.stringify(result);
        } catch (error) {
          return JSON.stringify(error instanceof ToolError ? { error: error.message, ...error.data }
            : { error: signal.aborted ? 'Voice tool call cancelled.' : 'Voice tool call could not be completed.' });
        } finally {
          for (const ref of attachments.refs()) if (!lifetime || !watcher.keep(ref)) await attachments.detach(ref);
        }
      });
    },
    start() {
      if (starting) return starting;
      const controller = new AbortController();
      lifetime = controller;
      starting = serialize(async () => { if (!controller.signal.aborted) { watcher.reset(); await poll(controller); } });
      return starting;
    },
    close() {
      lifetime?.abort();
      lifetime = undefined;
      starting = undefined;
      clearTimeout(timer);
      return serialize(async () => { for (const ref of attachments.refs()) await attachments.detach(ref); });
    },
  };
}
