import { randomUUID } from 'node:crypto';
import { RequestError, type PromptRequest, type PromptResponse } from '@agentclientprotocol/sdk/unstable';
import { readMessageDisplay, type Message, type SessionSnapshot } from '@felan-ai/session-protocol';
import type { SessionClient } from '../client/client.js';
import { resolveCommand } from './commands.js';
import { accepted, DaemonRequestError, readCurrentDaemonHistory, waitForDaemonRun } from './daemon-session.js';
import { prepareAcpPrompt } from './prompt.js';
import type { AcpProtocolUpdates } from './protocol-updates.js';
import { sanitizeAcpErrorMessage } from './session-updates.js';

export class AcpPromptRun {
  #runId: string | undefined;
  #cancelled = false;
  #runFinished = false;
  readonly #stopWaiting = new AbortController();

  constructor(
    private readonly daemon: SessionClient,
    private readonly sessionId: string,
    private readonly signal: AbortSignal,
    private readonly subagentsAnswered: (signal: AbortSignal) => Promise<void>,
  ) {}

  async run(content: PromptRequest['prompt'], snapshot: SessionSnapshot, updates: AcpProtocolUpdates): Promise<PromptResponse> {
    const prompt = await prepareAcpPrompt(content);
    if (this.#cancelled || this.signal.aborted) return { stopReason: 'cancelled' };
    const command = resolveCommand(content, prompt, snapshot.catalog);
    const visibleBefore = updates.visibleUpdates;
    const existing = new Set(snapshot.history.entries.map(message => message.id));
    const target = { session: this.sessionId };
    const result = command?.kind === 'invoke'
      ? accepted(await this.daemon.request('command.invoke', { name: command.name, arguments: command.arguments, ...(command.attachments ? { attachments: command.attachments } : {}) }, target))
      : command?.kind === 'compact'
        ? accepted(await this.daemon.request('compact', command.instructions ? { instructions: command.instructions } : {}, target))
        : accepted(await this.daemon.request('prompt', prompt, target));
    this.#runId = result.runId;
    let response: PromptResponse = { stopReason: 'end_turn' };
    if (result.runId) {
      if (this.#cancelled) await this.cancel(result.runId);
      await this.wait(result.runId, command?.kind === 'invoke' ? snapshot : undefined);
      const { snapshot: current } = await readCurrentDaemonHistory(this.daemon, this.sessionId, this.signal);
      updates.observe(current);
      response = { stopReason: this.#cancelled ? 'cancelled' : stopReason(current, existing) };
    }
    if (command && !this.#cancelled && updates.visibleUpdates === visibleBefore) {
      const name = command.kind === 'compact' ? 'compact' : command.name.replace(/^\//u, '');
      updates.send({ sessionUpdate: 'agent_message_chunk', messageId: randomUUID(),
        content: { type: 'text', text: `/${name} has no output to show in this client.` } });
    }
    await updates.flush();
    this.#runFinished = true;
    // Some clients drop open permission requests without answering once the prompt returns.
    await this.subagentsAnswered(AbortSignal.any([this.signal, this.#stopWaiting.signal]));
    return this.#cancelled ? { stopReason: 'cancelled' } : response;
  }

  async cancel(runId = this.#runId): Promise<void> {
    this.#cancelled = true;
    this.#stopWaiting.abort();
    if (runId && !this.#runFinished) accepted(await this.daemon.request('cancel', { runId }, { session: this.sessionId }));
  }

  private async wait(runId: string, beforeCommand: SessionSnapshot | undefined): Promise<void> {
    if (!beforeCommand) { await waitForDaemonRun(this.daemon, this.sessionId, runId, this.signal); return; }
    const abort = new AbortController();
    const signal = AbortSignal.any([this.signal, abort.signal]);
    const existing = new Set(beforeCommand.presentation.map(element => element.id));
    const dismissed = new Map<string, number>();
    let rejectView!: (error: unknown) => void;
    const viewFailure = new Promise<never>((_, reject) => { rejectView = reject; });
    const dismissViews = () => {
      const attachment = this.daemon.readAttachment(this.sessionId);
      const snapshot = attachment?.state.status === 'live' ? attachment.state.snapshot : undefined;
      if (signal.aborted || this.#cancelled || snapshot?.run.id !== runId || snapshot.run.state !== 'waiting') return;
      for (const element of snapshot.presentation) {
        if ((element.kind !== 'view' && element.kind !== 'document') || existing.has(element.id) || dismissed.get(element.id) === element.revision) continue;
        const close = element.actions.find(action => action.target === 'element' && action.outcome === 'cancel');
        if (!close) continue;
        dismissed.set(element.id, element.revision);
        // A view command can wait for Close even when no attached client can display it.
        void this.daemon.request('ui.action', { elementId: element.id, revision: element.revision, actionId: close.id,
          outcome: 'cancel', values: {} }, { session: this.sessionId }).then(accepted).catch(error => {
          if (!signal.aborted && !(error instanceof DaemonRequestError && error.code === 'stale_request')) rejectView(error);
        });
      }
    };
    const unsubscribe = this.daemon.subscribe(dismissViews);
    try { dismissViews(); await Promise.race([waitForDaemonRun(this.daemon, this.sessionId, runId, signal), viewFailure]); }
    finally { unsubscribe(); abort.abort(); }
  }
}

function stopReason(snapshot: SessionSnapshot, existing: ReadonlySet<Message['id']>): PromptResponse['stopReason'] {
  if (snapshot.run.state === 'interrupted') return 'cancelled';
  const message = [...snapshot.history.entries].reverse().find(message => message.role === 'assistant' && !existing.has(message.id));
  const display = readMessageDisplay(message?.details);
  if (display?.kind !== 'assistant') return 'end_turn';
  if (display.stopReason === 'aborted') return 'cancelled';
  if (display.stopReason === 'length') return 'max_tokens';
  if (display.stopReason === 'error') throw RequestError.internalError(undefined, sanitizeAcpErrorMessage(display.errorMessage ?? 'Model request failed'));
  return 'end_turn';
}
