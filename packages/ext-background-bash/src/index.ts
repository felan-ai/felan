import {
  RUN_HOLD_PENDING_EVENT,
  StringEnum,
  associateExtensionConfig,
  configField,
  createRuntimeCodingTools,
  defineExtensionConfig,
  type ExtensionContext,
  type FelanExtension,
  type RunHoldPendingEvent,
} from '@felan-ai/agent-core';
import { Type, type Static } from 'typebox';
import { normalizeBackgroundCommand } from './command-normalizer.js';
import { FOREGROUND_MAX_BYTES, FOREGROUND_MAX_LINES, runForegroundCommand } from './foreground.js';
import { isTerminalStatus, type BackgroundBashJob } from './job-store.js';
import { BackgroundBashManager } from './process-manager.js';
import { inspectBackgroundBashRuntime } from './runtime-support.js';
import { createCommonProcessPresentation } from './common-ui.js';
import { formatProcessListResult } from './list-result.js';
import {
  BACKGROUND_BASH_COMPLETION_MESSAGE_TYPE,
  type BackgroundProcessViewSource,
} from './presentation.js';

const STATUS_VALUES = ['running', 'completed', 'failed', 'killed', 'unknown', 'all'] as const;
const SIGNAL_VALUES = ['SIGTERM', 'SIGKILL'] as const;
const COMPLETION_POLL_MS = 500;
const BACKGROUND_TOOL_NAMES = [
  'list_background_bash',
  'read_background_bash',
  'wait_background_bash',
  'stop_background_bash',
  'write_background_bash',
] as const;

export function supportsBackgroundBashModel(model: unknown): boolean {
  return model !== undefined;
}

const createBashParams = (foregroundTimeoutSeconds: number) => Type.Object({
  command: Type.String({ description: 'Bash command to execute' }),
  timeout: Type.Optional(Type.Number({
    minimum: 0,
    description: `Seconds, not milliseconds, to wait before promoting the same process to the background. Defaults to and is capped at ${foregroundTimeoutSeconds}; 0 backgrounds immediately.`,
  })),
  background: Type.Optional(Type.Boolean({
    description: 'Start a background process and return immediately',
  })),
  tty: Type.Optional(Type.Boolean({ description: 'Start with a PTY so write_background_bash can send stdin and control bytes' })),
}, { additionalProperties: false });

const ListBackgroundBashParams = Type.Object({
  status: Type.Optional(StringEnum(STATUS_VALUES, { description: 'Filter processes by status' })),
  limit: Type.Optional(Type.Integer({ minimum: 1, maximum: 100, description: 'Recent page size. Default: 10.' })),
  cursor: Type.Optional(Type.String({ pattern: '^bash-[0-9]{14}-[a-f0-9]{6}$', description: 'Continue a previous page using its nextCursor.' })),
  search: Type.Optional(Type.String({ maxLength: 256, description: 'Search process IDs and commands; scans a bounded page at a time.' })),
}, { additionalProperties: false });

const ReadBackgroundBashParams = Type.Object({
  id: Type.String({ description: 'Background process id returned by bash' }),
  lines: Type.Optional(Type.Integer({
    minimum: 1,
    maximum: 1_000,
    description: 'Number of trailing log lines to return. Default: 80.',
  })),
}, { additionalProperties: false });

const WaitBackgroundBashParams = Type.Object({
  id: Type.String({ description: 'Background process id returned by bash' }),
  timeout: Type.Optional(Type.Number({ description: 'Maximum seconds to wait before returning current status' })),
}, { additionalProperties: false });

const StopBackgroundBashParams = Type.Object({
  id: Type.String({ description: 'Background process id returned by bash' }),
  signal: Type.Optional(StringEnum(SIGNAL_VALUES, { description: 'Signal to send. Default: SIGTERM.' })),
}, { additionalProperties: false });

const WriteBackgroundBashParams = Type.Object({
  id: Type.String({ description: 'Background process id returned by bash' }),
  chars: Type.String({ description: 'Exact text or control bytes to write to a PTY process' }),
}, { additionalProperties: false });

type BashParams = Static<ReturnType<typeof createBashParams>>;
type ListBackgroundBashParams = Static<typeof ListBackgroundBashParams>;
type ReadBackgroundBashParams = Static<typeof ReadBackgroundBashParams>;
type WaitBackgroundBashParams = Static<typeof WaitBackgroundBashParams>;
type StopBackgroundBashParams = Static<typeof StopBackgroundBashParams>;
type WriteBackgroundBashParams = Static<typeof WriteBackgroundBashParams>;

interface BackgroundBashDetails {
  background: true;
  id: string;
  pid?: number;
  status: string;
  logPath: string;
  infoPath: string;
  jobDir: string;
  command: string;
  originalCommand?: string;
  rtkRewriteRemoved?: boolean;
  cwd: string;
  startedAt: number;
}


export const BACKGROUND_BASH_CONFIG = defineExtensionConfig({
  id: 'backgroundBash',
  title: 'Background processes',
  fields: {
    foregroundTimeoutSeconds: configField.number({
      default: 120,
      description: 'Seconds before a foreground Bash command is promoted to the background',
      validate: (value) => typeof value === 'number' && Number.isFinite(value) && value >= 0
        ? undefined
        : 'must be a finite non-negative number',
    }),
  },
});

export function createBackgroundBashExtension(): FelanExtension {
  const extension: FelanExtension = (pi) => {
  const config = {
    foregroundTimeoutSeconds: Number(pi.config?.foregroundTimeoutSeconds ?? 120),
  };
  const commonPresentation = createCommonProcessPresentation(pi.ui);
  const storage = pi.runtime.storage('session');
  const manager = new BackgroundBashManager(pi.runtime);
  let pendingHold: AbortSignal | undefined;
  pi.events.on(RUN_HOLD_PENDING_EVENT, (event) => { pendingHold = (event as RunHoldPendingEvent).signal; });
  const foregroundBash = createRuntimeCodingTools(pi.runtime, { shellFlavor: 'posix' })
    .find((tool) => tool.name === 'bash')!;
  let helperToolsRegistered = false;
  let backgroundBashActive = false;
  let controlsRegistered = false;
  let completionPollingEnabled = false;
  let completionPollTimer: ReturnType<typeof setInterval> | undefined;
  let completionPollGeneration = 0;
  let completionPollRunningGeneration: number | undefined;
  /** Unawaited job writes; shutdown waits for them so none lands after the session's storage is released. */
  const pendingWrites = new Set<Promise<unknown>>();
  const trackWrite = <T>(write: Promise<T>): Promise<T> => {
    pendingWrites.add(write);
    void write.catch(() => {}).finally(() => { pendingWrites.delete(write); });
    return write;
  };
  let runtimeAvailable: boolean | undefined;
  let runtimeCheck: Promise<boolean> | undefined;
  const viewLifetime = new AbortController();
  const viewSource: BackgroundProcessViewSource = {
    list: status => manager.list(status), tail: (id, lines) => manager.tail(id, lines), stop: (id, signal) => manager.stop(id, signal),
    query: options => manager.query(options),
    write: async (id, chars) => { await manager.writeInteractive(id, chars); },
  };
  const watchedJobIds = new Set<string>();
  /** Notices sent but not yet stored: a queued steer that a stop or restart drops stays pending for the next runtime. */
  const unstoredNotices = new Set<string>();
  /** Notices whose message ended; Pi appends their entries after the message_end handlers, before its next event. */
  const storedNotices = new Set<string>();
  let sessionId: string | undefined;

  const clearCompletionPollTimer = () => {
    if (!completionPollTimer) return;
    clearInterval(completionPollTimer);
    completionPollTimer = undefined;
  };

  const deliverCompletion = (job: BackgroundBashJob) => {
    pi.sendMessage({
      customType: BACKGROUND_BASH_COMPLETION_MESSAGE_TYPE,
      content: formatCompletionNotice(job),
      display: true,
      details: { job: completionDetails(job) },
    }, {
      triggerTurn: true,
      deliverAs: 'steer',
    });
  };

  // A poll every 500 ms would otherwise make a host with one running job look busy for as long as the job runs.
  const observe = <T>(operation: () => Promise<T>): Promise<T> => pi.runtime.passive ? pi.runtime.passive(operation) : operation();

  const pollCompletions = async (generation: number) => {
    if (
      generation !== completionPollGeneration
      || completionPollRunningGeneration === generation
    ) return;
    completionPollRunningGeneration = generation;
    try {
      let changed = false;
      for (const id of [...watchedJobIds]) {
        let job: BackgroundBashJob;
        try {
          job = await observe(() => manager.get(id));
        } catch {
          continue;
        }
        if (
          generation !== completionPollGeneration
          || !completionPollingEnabled
          || !watchedJobIds.has(id)
        ) return;
        if (!isTerminalStatus(job.status.status)) continue;

        watchedJobIds.delete(id);
        changed = true;
        if (job.meta.notice !== undefined) {
          // Only the session owed the notice sends it, and it is settled once Pi stores its message.
          if (job.meta.notice !== 'pending' || job.meta.noticeSession !== sessionId) continue;
          unstoredNotices.add(id);
        }
        deliverCompletion(job);
      }
      if (changed) await commonPresentation.refresh().catch(() => {});
    } finally {
      if (completionPollRunningGeneration === generation) {
        completionPollRunningGeneration = undefined;
      }
      if (watchedJobIds.size === 0) clearCompletionPollTimer();
    }
  };

  const startCompletionPoll = (generation: number) => {
    trackWrite(pollCompletions(generation));
  };

  const ensureCompletionPolling = () => {
    if (!completionPollingEnabled || watchedJobIds.size === 0 || completionPollTimer) return;
    const generation = completionPollGeneration;
    completionPollTimer = setInterval(() => startCompletionPoll(generation), COMPLETION_POLL_MS);
    completionPollTimer.unref?.();
    startCompletionPoll(generation);
  };

  const watchCompletion = (id: string) => {
    watchedJobIds.add(id);
    ensureCompletionPolling();
  };

  /** Only the session owed the notice records it; another session in the root seeing the job leaves it pending. */
  const claimNotice = async (job: BackgroundBashJob): Promise<boolean> => job.meta.noticeSession !== undefined
    && job.meta.noticeSession === sessionId
    && manager.settleNotice(job.meta.id, job.meta.noticeSession);

  /** The agent saw the terminal state; a failed write only risks a duplicate notice later. */
  const acknowledgeCompletion = async (job: BackgroundBashJob) => {
    suppressCompletion(job.meta.id);
    if (job.meta.notice === 'pending') await claimNotice(job).catch(() => false);
  };

  /**
   * Watches the jobs a previous runtime or daemon left owing this session a notice; finished ones are delivered by the
   * next poll. A foreground job whose tool call ended with an earlier process is promoted, whichever session owns it,
   * so the root can see and stop it.
   */
  const restoreCompletionWatches = async () => {
    if (sessionId === undefined) return;
    for (const job of await manager.pendingNotices()) {
      if (manager.isForegroundOrphan(job)) await manager.markPromoted(job.meta.id, 'detached');
      else if (job.meta.foreground !== undefined) continue;
      if (job.meta.noticeSession === sessionId) watchedJobIds.add(job.meta.id);
    }
    ensureCompletionPolling();
  };

  const suppressCompletion = (id: string): boolean => {
    const removed = watchedJobIds.delete(id);
    if (watchedJobIds.size === 0) clearCompletionPollTimer();
    return removed;
  };

  const resumeCompletionPolling = () => {
    completionPollingEnabled = true;
    ensureCompletionPolling();
  };

  const pauseCompletionPolling = () => {
    completionPollingEnabled = false;
    completionPollGeneration += 1;
    completionPollRunningGeneration = undefined;
    clearCompletionPollTimer();
  };

  const clearCompletionWatches = () => {
    pauseCompletionPolling();
    watchedJobIds.clear();
  };

  const openProcessView = async () => {
    viewLifetime.signal.throwIfAborted();
    if (!backgroundBashActive) {
      await pi.ui.notify({ text: 'Background processes are unavailable in this runtime.', level: 'info' });
      return;
    }
    await commonPresentation.show(viewSource, viewLifetime.signal);
  };

  const registerBackgroundBash = () => {
    if (backgroundBashActive) return;
    pi.registerTool({
      name: 'bash',
      label: 'bash',
      description: 'Execute a Bash command in the current working directory. Set background: true for long-running commands and inspect output with read_background_bash.',
      promptSnippet: 'Execute Bash commands, optionally as background processes with background: true',
      promptGuidelines: [
        'Use bash with background: true for long-running commands such as dev servers, watchers, and scripts the agent should not block on.',
        'Use tty: true when a command needs interactive stdin or control bytes; write_background_bash sends exact input to it.',
        `Foreground commands are promoted to the background after their timeout in seconds, at most ${config.foregroundTimeoutSeconds}, without restarting; timeout: 0 promotes immediately.`,
        'Background process completion messages arrive automatically; continue useful work instead of polling when the current task does not need to block.',
        'After starting a background process, inspect output with read_background_bash; do not use wait_background_bash just to read output.',
        'Use wait_background_bash only when you need to wait for the process to finish or check whether it has finished.',
        'Use list_background_bash to discover processes started in this root session and workspace, including its subagents.',
      ],
      parameters: createBashParams(config.foregroundTimeoutSeconds),
      async execute(_toolCallId, params: BashParams, signal, _onUpdate, ctx) {
        if (signal?.aborted) throw new Error('Command cancelled');
        const noticeSession = ctx.sessionManager.getSessionId();
        const timeoutSeconds = params.timeout ?? config.foregroundTimeoutSeconds;
        // Some models pass milliseconds; the configured timeout caps the wait so a misread value cannot block the session for hours.
        const foregroundSeconds = Math.min(timeoutSeconds, config.foregroundTimeoutSeconds);
        const interactive = params.tty === true;
        const foreground = !interactive && params.background !== true && foregroundSeconds > 0;
        const normalized = interactive || foreground
          ? { command: params.command, rtkRewriteRemoved: false }
          : normalizeBackgroundCommand(params.command);
        let job: BackgroundBashJob;
        if (foreground) {
          const result = await runForegroundCommand(manager, pi.runtime, storage, params.command, {
            timeoutMs: foregroundSeconds * 1_000,
            noticeSession,
            ...(signal === undefined ? {} : { signal }),
          });
          if (result.kind === 'exited') {
            const notice = result.truncated
              ? `\n\n[Output truncated to the last ${FOREGROUND_MAX_LINES} lines / ${FOREGROUND_MAX_BYTES / 1024} KB${result.fullOutputPath ? `. Full output: ${result.fullOutputPath}` : ''}]`
              : '';
            return {
              content: [{ type: 'text', text: `Exit: ${result.exitCode ?? result.signal ?? '-'}\n\n${result.output || '(no output)'}${notice}` }],
              details: {
                background: false,
                ...(result.exitCode === undefined ? {} : { exitCode: result.exitCode }),
                ...(result.signal === undefined ? {} : { signal: result.signal }),
                truncated: result.truncated,
                ...(result.fullOutputPath === undefined ? {} : { fullOutputPath: result.fullOutputPath }),
              },
            };
          }
          job = result.job;
        } else {
          job = interactive
            ? (await manager.startInteractive(normalized.command, { noticeSession })).job
            : await manager.start(normalized.command, { noticeSession });
        }
        if (signal?.aborted) {
          if (interactive) await manager.stopInteractive(job.meta.id).catch(() => {});
          else await manager.stop(job.meta.id).catch(() => {});
          // The cancelled call returns no job, so no notice is owed for it.
          await manager.settleNotice(job.meta.id, noticeSession).catch(() => {});
          throw new Error('Command cancelled');
        }
        if (interactive && params.background !== true && timeoutSeconds > 0) {
          try {
            const deadline = Date.now() + timeoutSeconds * 1_000;
            let result = await manager.readInteractive(job.meta.id, Math.max(0, deadline - Date.now()), signal);
            if (signal?.aborted) throw new Error('Command cancelled');
            while (result.running && Date.now() < deadline) {
              result = await manager.readInteractive(job.meta.id, Math.max(0, deadline - Date.now()), signal);
              if (signal?.aborted) throw new Error('Command cancelled');
            }
            if (!result.running) {
              const completed = await manager.get(job.meta.id);
              await acknowledgeCompletion(completed);
              return {
                content: [{ type: 'text', text: formatForegroundOutput(completed, result.output) }],
                details: { background: false, id: job.meta.id, status: completed.status.status, output: result.output },
              };
            }
          } catch (error) {
            if (signal?.aborted) {
              await manager.stopInteractive(job.meta.id, 'SIGTERM').catch(() => {});
              await manager.settleNotice(job.meta.id, noticeSession).catch(() => {});
              throw new Error('Command cancelled', { cause: error });
            }
            throw error;
          }
        }
        if (!foreground && params.background !== true) await manager.markPromoted(job.meta.id, interactive ? 'pty' : 'detached');
        watchCompletion(job.meta.id);
        const notice = normalized.rtkRewriteRemoved
          ? '\n\nRTK rewrite was removed for this background process so output streams directly to the log file.'
          : '';
        const details: BackgroundBashDetails = {
          background: true,
          id: job.meta.id,
          status: job.status.status,
          logPath: job.meta.logPath,
          infoPath: job.meta.infoPath,
          jobDir: job.meta.jobDir,
          command: job.meta.command,
          cwd: job.meta.cwd,
          startedAt: job.meta.startedAt,
          ...(job.status.pid ?? job.meta.pid) === undefined
            ? {}
            : { pid: job.status.pid ?? job.meta.pid },
          ...(normalized.originalCommand === undefined
            ? {}
            : { originalCommand: normalized.originalCommand }),
          ...(normalized.rtkRewriteRemoved ? { rtkRewriteRemoved: true } : {}),
          ...(interactive ? { tty: true } : {}),
        };
        return {
          content: [{ type: 'text', text: `${formatStarted(job)}${notice}` }],
          details,
        };
      },
    });
    backgroundBashActive = true;
  };

  const registerHelperTools = () => {
    if (helperToolsRegistered) return;
    helperToolsRegistered = true;
    pi.registerTool({
      name: 'list_background_bash',
      label: 'List background processes',
      description: 'List a bounded recent page of root-session workspace processes, including subagents. Follow nextCursor for older results; use status: running to search for older running jobs.',
      promptSnippet: 'List workspace background processes and their status',
      parameters: ListBackgroundBashParams,
      async execute(_toolCallId, params: ListBackgroundBashParams, _signal, _onUpdate, _ctx) {
        const page = await manager.query(params);
        const jobs = page.jobs;
        for (const job of jobs) {
          if (isTerminalStatus(job.status.status)) await acknowledgeCompletion(job);
        }
        return formatProcessListResult(page);
      },
    });

    pi.registerTool({
      name: 'read_background_bash',
      label: 'Read background process',
      description: 'Read the trailing output of a background process by id.',
      promptSnippet: 'Read output from a background process by id',
      parameters: ReadBackgroundBashParams,
      async execute(_toolCallId, params: ReadBackgroundBashParams, _signal, _onUpdate, _ctx) {
        const output = await manager.tail(params.id, params.lines ?? 80);
        const job = await manager.get(params.id);
        if (isTerminalStatus(job.status.status)) await acknowledgeCompletion(job);
        await commonPresentation.refresh().catch(() => {});
        return {
          content: [{ type: 'text', text: output }],
          details: { id: params.id, status: job.status.status, lines: params.lines ?? 80 },
        };
      },
    });

    pi.registerTool({
      name: 'wait_background_bash',
      label: 'Wait for background process',
      description: 'Wait for a background process to finish, or return current status after a timeout. Use read_background_bash for output.',
      promptSnippet: 'Wait for a background process and return its status',
      parameters: WaitBackgroundBashParams,
      async execute(_toolCallId, params: WaitBackgroundBashParams, signal, _onUpdate, _ctx) {
        const wasWatched = suppressCompletion(params.id);
        let result: Awaited<ReturnType<BackgroundBashManager['wait']>>;
        try {
          // The process outlives a host restart, but a wait longer than the host's limit would cancel the restart.
          result = await manager.wait(params.id, params.timeout, signal, () => pendingHold?.aborted === false);
        } catch (error) {
          if (wasWatched) watchCompletion(params.id);
          throw error;
        }
        if (wasWatched && result.timedOut) watchCompletion(params.id);
        if (!result.timedOut) await acknowledgeCompletion(result.job);
        await commonPresentation.refresh().catch(() => {});
        return {
          content: [{ type: 'text', text: formatWaitResult(result.job, result.timedOut) }],
          details: { job: result.job, timedOut: result.timedOut },
        };
      },
    });

    pi.registerTool({
      name: 'stop_background_bash',
      label: 'Stop background process',
      description: 'Stop a running background process by id and mark it as killed.',
      promptSnippet: 'Stop a running background process by id',
      parameters: StopBackgroundBashParams,
      async execute(_toolCallId, params: StopBackgroundBashParams, _signal, _onUpdate, _ctx) {
        const wasWatched = suppressCompletion(params.id);
        let job: BackgroundBashJob;
        try {
          job = await manager.stop(params.id, params.signal ?? 'SIGTERM');
        } catch (error) {
          if (wasWatched) watchCompletion(params.id);
          throw error;
        }
        if (isTerminalStatus(job.status.status)) await acknowledgeCompletion(job);
        await commonPresentation.refresh().catch(() => {});
        return {
          content: [{ type: 'text', text: `Background process stop result.\n\n${formatJobDetails(job)}` }],
          details: { job },
        };
      },
    });

    pi.registerTool({
      name: 'write_background_bash',
      label: 'Write to background process',
      description: 'Write exact text or control bytes to a running background process with a PTY.',
      promptSnippet: 'Send stdin or control bytes to a background process with a PTY',
      parameters: WriteBackgroundBashParams,
      async execute(_toolCallId, params: WriteBackgroundBashParams, _signal, _onUpdate, _ctx) {
        const result = await manager.writeInteractive(params.id, params.chars);
        const job = await manager.get(params.id);
        if (!result.running) await acknowledgeCompletion(job);
        return {
          content: [{ type: 'text', text: result.output || '(no output)' }],
          details: { id: params.id, status: job.status.status, tty: true },
        };
      },
    });
  };

  pi.registerCommand('processes', {
      description: 'View processes and logs',
      handler: async () => openProcessView(),
  });
  const registerControls = () => {
    if (controlsRegistered) return;
    controlsRegistered = true;
    pi.registerShortcut('ctrl+shift+j', {
      description: 'View processes and logs',
      handler: openProcessView,
    });
  };

  const activateRegisteredTools = () => {
    if (!helperToolsRegistered || !backgroundBashActive) return;
    pi.setActiveTools([...new Set([...pi.getActiveTools(), 'bash', ...BACKGROUND_TOOL_NAMES])]);
  };

  const ensureRuntimeAvailable = async (): Promise<boolean> => {
    if (runtimeAvailable !== undefined) return runtimeAvailable;
    runtimeCheck ??= inspectBackgroundBashRuntime(pi.runtime)
      .then((status) => {
        runtimeAvailable = status.available;
        return status.available;
      })
      .finally(() => {
        runtimeCheck = undefined;
      });
    return runtimeCheck;
  };

  const enableExtension = async (_ctx: ExtensionContext) => {
    if (!await ensureRuntimeAvailable()) {
      disableExtension();
      return;
    }
    registerBackgroundBash();
    registerHelperTools();
    activateRegisteredTools();
    resumeCompletionPolling();
  };

  const disableExtension = () => {
    pauseCompletionPolling();
    if (!helperToolsRegistered || !backgroundBashActive) return;
    pi.registerTool({ ...foregroundBash });
    backgroundBashActive = false;
    const backgroundNames: ReadonlySet<string> = new Set(BACKGROUND_TOOL_NAMES);
    pi.setActiveTools([
      ...new Set([
        ...pi.getActiveTools().filter((name) => !backgroundNames.has(name)),
        'bash',
      ]),
    ]);
  };

  pi.on('message_end', (event) => {
    const { message } = event;
    if (message.role !== 'custom' || message.customType !== BACKGROUND_BASH_COMPLETION_MESSAGE_TYPE) return;
    const id = completionJobId(message.details);
    if (id !== undefined && unstoredNotices.delete(id)) storedNotices.add(id);
  });
  /** A failed write only risks a duplicate notice later. */
  const settleStoredNotices = () => {
    for (const id of storedNotices) {
      storedNotices.delete(id);
      if (sessionId !== undefined) trackWrite(manager.settleNotice(id, sessionId)).catch(() => false);
    }
  };
  pi.on('message_start', settleStoredNotices);
  pi.on('agent_end', settleStoredNotices);
  pi.on('session_start', async (_event, ctx) => {
    sessionId = ctx.sessionManager.getSessionId();
    manager.setSessionId(sessionId);
    registerControls();
    await enableExtension(ctx);
    if (backgroundBashActive) {
      await restoreCompletionWatches().catch((error: unknown) => {
        pi.runtime.logger.warn({ component: 'background-bash', error: error instanceof Error ? error.message : String(error) },
          'Finish notices of earlier background processes could not be restored.');
      });
    }
  });
  pi.on('model_select', async (_event, ctx) => {
    await enableExtension(ctx);
  });
  pi.on('session_shutdown', async (event) => {
    viewLifetime.abort();
    clearCompletionWatches();
    try {
      // A settled notice can start another write, so drain until none is left.
      while (pendingWrites.size > 0) await Promise.allSettled([...pendingWrites]);
      await commonPresentation.dispose();
    }
    finally {
      if (event.reason !== 'reload') await manager.shutdownInteractive();
    }
  });
  };
  associateExtensionConfig(extension, BACKGROUND_BASH_CONFIG);
  return extension;
}

const backgroundBashExtension = createBackgroundBashExtension();

export { inspectBackgroundBashRuntime } from './runtime-support.js';
export type { BackgroundBashRuntimeStatus } from './runtime-support.js';

function formatDate(ms: number | undefined): string {
  return ms ? new Date(ms).toISOString() : '-';
}

function formatDuration(job: BackgroundBashJob): string {
  const end = job.status.completedAt ?? Date.now();
  const seconds = Math.max(0, Math.round((end - job.meta.startedAt) / 1_000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  return `${minutes}m${seconds % 60}s`;
}

function formatJobDetails(job: BackgroundBashJob): string {
  return [
    `ID: ${job.meta.id}`,
    `Status: ${job.status.status}`,
    `PID: ${job.status.pid ?? job.meta.pid ?? '-'}`,
    `Exit code: ${job.status.exitCode ?? '-'}`,
    `Signal: ${job.status.signal ?? '-'}`,
    `Error: ${job.status.error ?? '-'}`,
    `Started: ${formatDate(job.meta.startedAt)}`,
    `Completed: ${formatDate(job.status.completedAt)}`,
    `Duration: ${formatDuration(job)}`,
    `Log: ${job.meta.logPath}`,
    `Info: ${job.meta.infoPath}`,
    `Process dir: ${job.meta.jobDir}`,
    `Command: ${job.meta.command}`,
  ].join('\n');
}

function formatStarted(job: BackgroundBashJob): string {
  return `Started background process.\n\n${formatJobDetails(job)}\n\nCompletion will be delivered automatically. Use list_background_bash to see processes, read_background_bash with id "${job.meta.id}" to inspect output, wait_background_bash when the current task must block, or stop_background_bash to stop it.`;
}

function formatCompletionNotice(job: BackgroundBashJob): string {
  return `Background process reached terminal status: ${job.status.status}.\n\n${formatJobDetails(job)}\n\nUse read_background_bash with id "${job.meta.id}" if its output is needed.`;
}

function completionDetails(job: BackgroundBashJob) {
  return {
    id: job.meta.id,
    status: job.status.status,
    command: job.meta.command,
    cwd: job.meta.cwd,
    logPath: job.meta.logPath,
    infoPath: job.meta.infoPath,
    startedAt: job.meta.startedAt,
    ...(job.status.completedAt === undefined ? {} : { completedAt: job.status.completedAt }),
    ...(job.status.exitCode === undefined ? {} : { exitCode: job.status.exitCode }),
    ...(job.status.signal === undefined ? {} : { signal: job.status.signal }),
    ...(job.status.error === undefined ? {} : { error: job.status.error }),
  };
}

function completionJobId(details: unknown): string | undefined {
  const job = typeof details === 'object' && details !== null ? Reflect.get(details, 'job') : undefined;
  const id = typeof job === 'object' && job !== null ? Reflect.get(job, 'id') : undefined;
  return typeof id === 'string' ? id : undefined;
}

function formatWaitResult(job: BackgroundBashJob, timedOut: boolean): string {
  const heading = timedOut
    ? 'Background process is still running.'
    : 'Background process finished.';
  return `${heading}\n\n${formatJobDetails(job)}\n\nUse read_background_bash with id "${job.meta.id}" to inspect output.`;
}

function formatForegroundOutput(job: BackgroundBashJob, output: string): string {
  const exit = job.status.exitCode ?? job.status.signal ?? '-';
  return `Exit: ${exit}\n\n${output || '(no output)'}`;
}

export type { BackgroundBashDetails };
export { BACKGROUND_BASH_COMPLETION_MESSAGE_TYPE } from './presentation.js';
export type { BackgroundProcessViewSource } from './presentation.js';
export { BackgroundBashManager } from './process-manager.js';
export { BackgroundBashCoordinator } from './coordinator.js';
export type { InteractiveBashProcess } from './coordinator.js';
export type {
  BackgroundBashInfo,
  BackgroundBashJob,
  BackgroundBashMeta,
  BackgroundBashNotice,
  BackgroundBashStatus,
  BackgroundBashStatusFile,
  BackgroundBashStatusFilter,
  BackgroundBashQuery,
  BackgroundBashPage,
} from './job-store.js';
export default backgroundBashExtension;
associateExtensionConfig(backgroundBashExtension, BACKGROUND_BASH_CONFIG);
