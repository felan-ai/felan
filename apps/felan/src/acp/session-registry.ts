import { RequestError, type AgentContext, type ClientCapabilities, type CloseSessionRequest, type ForkSessionRequest, type ListSessionsRequest, type LoadSessionRequest, type NewSessionRequest, type PromptRequest, type ResumeSessionRequest, type SetSessionConfigOptionRequest, type SetSessionModeRequest, type SetSessionTitleRequest } from '@agentclientprotocol/sdk/unstable';
import { isAbsolute, resolve } from 'node:path';
import { watchDaemonBuildMismatch } from '../client/build-mismatch.js';
import type { SessionClient } from '../client/client.js';
import { AcpActiveConfig, liveSnapshot } from './active-config.js';
import { readClientSupport } from './client-support.js';
import { availableCommands } from './commands.js';
import { accepted, createDaemonClient, daemonRestartRecovery, DaemonRequestError, readDaemonHistory, waitForDaemonAttachment, type DaemonClientOptions } from './daemon-session.js';
import { AcpOutbox } from './outbox.js';
import { AcpPromptRun } from './prompt-run.js';
import { AcpProtocolInteractions } from './protocol-interactions.js';
import { AcpProtocolUpdates } from './protocol-updates.js';
import { cloneAcpSession, deleteAcpSession, listAcpSessions, readAcpAuthStatus, setAcpSessionTitle } from './session-catalog.js';
import { AcpToolCallIdRegistry, sanitizeAcpErrorMessage } from './session-updates.js';
import { AcpSubagentSessions } from './subagent-sessions.js';

export interface AcpSessionRegistryOptions extends DaemonClientOptions {
  readonly writeDiagnostic?: (message: string) => void;
  /** Attaches without requiring the ACP strict policy. */
  readonly autoApprove?: boolean;
}

interface ActiveAcpSession {
  readonly sessionId: string;
  readonly updates: AcpProtocolUpdates;
  readonly interactions: AcpProtocolInteractions;
  readonly lifetime: AbortController;
  readonly subagents: AcpSubagentSessions;
  ready: boolean;
  readonly started: Promise<void>;
  readonly config: AcpActiveConfig;
  commandsFingerprint?: string;
  activePrompt?: AcpPromptRun;
}

export class AcpSessionRegistry {
  readonly #sessions = new Map<string, ActiveAcpSession>();
  readonly #sessionWork = new Map<string, Promise<void>>();
  readonly #childSessions = new Set<string>();
  readonly #writeDiagnostic: (message: string) => void;
  #support = readClientSupport({});
  #client: SessionClient | undefined;
  #connecting: Promise<SessionClient> | undefined;
  #unsubscribe: (() => void) | undefined;
  #stopBuildMismatchWatch: (() => void) | undefined;
  #disposed = false;
  #disposePromise: Promise<void> | undefined;

  constructor(readonly options: AcpSessionRegistryOptions = {}) {
    this.#writeDiagnostic = options.writeDiagnostic ?? (() => {});
  }

  initialize(capabilities: ClientCapabilities): void {
    this.#assertOpen();
    this.#support = readClientSupport(capabilities);
  }

  newSession(params: NewSessionRequest, client: AgentContext) {
    return this.#handle(async () => {
      const cwd = validateSessionRequest(params);
      const daemon = await this.#connect();
      const { sessionId } = accepted(await daemon.request('sessions.create', { cwd, ...this.#policy() }));
      const config = await this.#forSession(sessionId, () => this.#attach(sessionId, cwd, client, false));
      return { sessionId, ...config };
    });
  }

  loadSession(params: LoadSessionRequest, client: AgentContext) {
    return this.#openExisting(params, client, true);
  }

  resumeSession(params: ResumeSessionRequest, client: AgentContext) {
    return this.#openExisting(params, client, false);
  }

  #openExisting(params: LoadSessionRequest | ResumeSessionRequest, client: AgentContext, replay: boolean) {
    return this.#forSession(params.sessionId, async () => {
      const cwd = validateSessionRequest(params);
      await this.#connect();
      return this.#attach(params.sessionId, cwd, client, replay);
    });
  }

  forkSession(params: ForkSessionRequest, client: AgentContext) {
    return this.#handle(async () => {
      this.#assertNotChild(params.sessionId);
      const cwd = validateSessionRequest(params);
      if (params.cursorId != null) throw RequestError.invalidParams(undefined, 'Fork cursors are not supported');
      const sessionId = await this.#forSession(params.sessionId, async () => cloneAcpSession(await this.#connect(), { sessionId: params.sessionId, cwd }));
      const config = await this.#forSession(sessionId, () => this.#attach(sessionId, cwd, client, false));
      return { sessionId, ...config };
    });
  }

  listSessions(params: ListSessionsRequest) {
    return this.#handle(async () => listAcpSessions(await this.#connect(), params));
  }

  setTitle(params: SetSessionTitleRequest) {
    return this.#forSession(params.sessionId, async () => setAcpSessionTitle(await this.#connect(), params));
  }

  deleteSession(sessionId: string) {
    return this.#forSession(sessionId, async () => {
      const daemon = await this.#connect();
      await this.#close(sessionId);
      await deleteAcpSession(daemon, sessionId);
      return {};
    });
  }

  authStatus() { return this.#handle(async () => readAcpAuthStatus(await this.#connect())); }

  async #connect(): Promise<SessionClient> {
    this.#assertOpen();
    if (this.#client?.status === 'ready') return this.#client;
    const connecting = this.#connecting ??= this.#connectClient();
    try { return await connecting; }
    finally { if (this.#connecting === connecting) this.#connecting = undefined; }
  }

  async #connectClient(): Promise<SessionClient> {
    if (!this.#client) {
      const daemon = await createDaemonClient(this.options, 'acp', this.#support.forms
        ? ['tool_approval', 'select', 'confirm', 'input', 'editor', 'form', 'dependency'] : ['tool_approval'], ['ui.action']);
      if (this.#disposed) { daemon.close(); this.#assertOpen(); }
      this.#client = daemon;
      this.#stopBuildMismatchWatch = watchDaemonBuildMismatch(daemon,
        daemonRestartRecovery(this.options.daemonRuntime), message => this.#writeDiagnostic(message));
      this.#unsubscribe = daemon.subscribe(() => this.#observe());
    }
    await this.#client.connect();
    this.#assertOpen();
    return this.#client;
  }

  async #attach(sessionId: string, cwd: string, client: AgentContext, replay: boolean) {
    if (this.#sessions.has(sessionId)) throw RequestError.invalidParams({ sessionId }, 'Session is already active or loading');
    const openedAt = Date.now();
    const daemon = this.#client!;
    const lifetime = new AbortController();
    let active: ActiveAcpSession | undefined;
    let start!: () => void;
    const started = new Promise<void>(resolve => { start = resolve; });
    try {
      for (const other of this.#sessions.values()) await other.subagents.leaveLegacy(sessionId);
      const { snapshot } = accepted(await daemon.attach(sessionId, this.#policy()));
      this.#assertOpen();
      if (!pathsEqual(snapshot.cwd, cwd)) throw RequestError.invalidParams({ sessionId, cwd }, 'Session cwd does not match the persisted session');
      const outbox = new AcpOutbox(client, () => !lifetime.signal.aborted && !this.#disposed);
      const updates: AcpProtocolUpdates = new AcpProtocolUpdates(sessionId, cwd, outbox, new AcpToolCallIdRegistry(), this.#support, undefined,
        { linkAgent: (executionId, toolCallId, content) => subagents.linkAgent(sessionId, executionId, toolCallId, content) });
      const config = new AcpActiveConfig(snapshot, updates);
      const report = (error: unknown) => this.#writeDiagnostic(sanitizeAcpErrorMessage(error));
      const subagents = new AcpSubagentSessions({ daemon, client, root: updates, report, openedAt,
        rootInUse: id => this.#sessions.has(id) || this.#sessionWork.has(id),
        expose: id => this.#childSessions.add(id), autoApproves: () => config.autoApprove });
      active = { sessionId, updates, config, lifetime, started, ready: false, subagents,
        interactions: new AcpProtocolInteractions(daemon, sessionId, client, updates, this.#support.forms,
          report,
          () => [...this.#sessions.values()].find(session => session.ready && !session.lifetime.signal.aborted)?.sessionId === sessionId,
          session => subagents.handlesLegacy(session), () => config.autoApprove) };
      this.#sessions.set(sessionId, active);
      const history = await readDaemonHistory(daemon, sessionId, snapshot);
      if (replay) await updates.replay(history); else updates.absorbHistory(history);
      lifetime.signal.throwIfAborted();
      const attached = active;
      // The SDK writes the response after the handler resolves. Keep daemon updates gated until then.
      setImmediate(() => {
        start();
        if (lifetime.signal.aborted) return;
        attached.ready = true;
        try { this.#observe(); } catch (error) { this.#writeDiagnostic(sanitizeAcpErrorMessage(error)); }
      });
      return config.initial;
    } catch (error) {
      lifetime.abort(); start();
      if (active) { active.interactions.close(); active.subagents.stop(); this.#sessions.delete(sessionId); }
      if (daemon.readAttachment(sessionId)) await daemon.detach(sessionId).catch(() => {});
      throw error;
    }
  }

  #observe(): void {
    const daemon = this.#client;
    if (!daemon) return;
    for (const active of this.#sessions.values()) {
      if (!active.ready || active.lifetime.signal.aborted) continue;
      const snapshot = liveSnapshot(daemon, active.sessionId);
      if (snapshot) {
        active.updates.observe(snapshot);
        active.config.observe(snapshot);
        const commands = availableCommands(snapshot.catalog);
        const fingerprint = JSON.stringify(commands);
        if (fingerprint !== active.commandsFingerprint) {
          active.commandsFingerprint = fingerprint;
          active.updates.send({ sessionUpdate: 'available_commands_update', availableCommands: commands });
        }
      }
      active.subagents.observe();
      active.interactions.reconcile();
    }
  }

  #policy(): { requirePolicy?: 'acp-strict' } { return this.options.autoApprove ? {} : { requirePolicy: 'acp-strict' }; }

  prompt(params: PromptRequest, _client: AgentContext) {
    return this.#handle(async () => {
      const active = this.#require(params.sessionId);
      if (active.activePrompt) throw RequestError.invalidRequest({ sessionId: params.sessionId }, 'Only one prompt may run per session');
      const daemon = this.#client!;
      const run = new AcpPromptRun(daemon, params.sessionId, active.lifetime.signal);
      active.activePrompt = run;
      try {
        await active.started;
        active.lifetime.signal.throwIfAborted();
        const snapshot = await waitForDaemonAttachment(daemon, params.sessionId, active.lifetime.signal);
        return await run.run(params.prompt, snapshot, active.updates);
      } finally { delete active.activePrompt; }
    });
  }

  cancel(sessionId: string): Promise<void> {
    return this.#handle(async () => {
      if (this.#childSessions.has(sessionId)) {
        await Promise.all([...this.#sessions.values()].map(active => active.subagents.cancel(sessionId)));
        return;
      }
      const active = this.#sessions.get(sessionId);
      if (!active || active.lifetime.signal.aborted) return;
      if (active.activePrompt) await active.activePrompt.cancel();
      else {
        const runId = liveSnapshot(this.#client!, sessionId)?.run.id;
        if (runId) accepted(await this.#client!.request('cancel', { runId }, { session: sessionId }));
      }
    });
  }

  setConfigOption(params: SetSessionConfigOptionRequest) {
    return this.#handle(() => this.#changeConfig(params.sessionId, params.configId, params.value));
  }

  setMode(params: SetSessionModeRequest) {
    return this.#handle(async () => { await this.#changeConfig(params.sessionId, 'mode', params.modeId); return {}; });
  }

  async #changeConfig(sessionId: string, id: string, value: string | boolean) {
    const active = this.#require(sessionId);
    await active.started;
    return active.config.change(this.#client!, active.lifetime.signal, id, value, () => this.#observe());
  }

  closeSession(params: CloseSessionRequest) {
    return this.#forSession(params.sessionId, async () => { await this.#close(params.sessionId); return {}; });
  }

  async #close(sessionId: string): Promise<void> {
    const active = this.#sessions.get(sessionId);
    if (!active) return;
    this.#sessions.delete(sessionId);
    active.lifetime.abort(); active.interactions.close();
    this.#observe();
    await active.subagents.close();
    accepted(await this.#client!.detach(sessionId));
  }

  dispose(): Promise<void> {
    if (this.#disposePromise) return this.#disposePromise;
    this.#disposed = true;
    this.#stopBuildMismatchWatch?.();
    this.#unsubscribe?.();
    for (const active of this.#sessions.values()) { active.lifetime.abort(); active.interactions.close(); active.subagents.stop(); }
    this.#sessions.clear();
    this.#childSessions.clear();
    // Closing only the connection preserves admitted runs and durable pending interactions.
    this.#client?.close();
    this.#disposePromise = Promise.resolve();
    return this.#disposePromise;
  }

  #require(session: string): ActiveAcpSession {
    this.#assertOpen();
    this.#assertNotChild(session);
    const active = this.#sessions.get(session);
    if (!active) throw RequestError.resourceNotFound(session);
    return active;
  }

  #assertOpen(): void { if (this.#disposed) throw RequestError.internalError(undefined, 'ACP server is closed'); }

  #assertNotChild(sessionId: string): void {
    if (this.#childSessions.has(sessionId)) throw RequestError.invalidParams({ sessionId }, 'Subagent sessions do not accept this request');
  }

  async #handle<T>(operation: () => Promise<T>): Promise<T> {
    try { this.#assertOpen(); return await operation(); }
    catch (error) { throw toAcpDaemonError(error); }
  }

  #forSession<T>(sessionId: string, operation: () => Promise<T>): Promise<T> {
    const work = (this.#sessionWork.get(sessionId) ?? Promise.resolve()).then(() => this.#handle(async () => {
      this.#assertNotChild(sessionId);
      return operation();
    }));
    const settled = work.then(() => {}, () => {});
    this.#sessionWork.set(sessionId, settled);
    void settled.then(() => { if (this.#sessionWork.get(sessionId) === settled) this.#sessionWork.delete(sessionId); });
    return work;
  }

}

function validateSessionRequest(params: Pick<NewSessionRequest, 'cwd' | 'additionalDirectories' | 'systemPrompt'>): string {
  if (!isAbsolute(params.cwd)) throw RequestError.invalidParams({ cwd: params.cwd }, 'cwd must be an absolute path');
  if (params.additionalDirectories?.length) throw RequestError.invalidParams(undefined, 'Additional directories are not supported');
  if (params.systemPrompt != null) throw RequestError.invalidParams(undefined, 'System prompts are not supported');
  return resolve(params.cwd);
}

function pathsEqual(left: string, right: string): boolean {
  return process.platform === 'win32' ? resolve(left).toLowerCase() === resolve(right).toLowerCase() : resolve(left) === resolve(right);
}

function toAcpDaemonError(error: unknown): RequestError {
  if (error instanceof RequestError) return error;
  if (error instanceof DaemonRequestError) {
    const data = { code: error.code, outcome: error.outcome, retryable: error.retryable };
    const message = sanitizeAcpErrorMessage(error.message);
    if (error.code === 'auth_required' || error.code === 'authentication_required') return RequestError.authRequired(data, message);
    if (error.code === 'not_found') return RequestError.resourceNotFound('session');
    if (['busy', 'invalid_request', 'legacy_session'].includes(error.code)) return RequestError.invalidRequest(data, message);
    return RequestError.internalError(data, message);
  }
  return RequestError.internalError(undefined, sanitizeAcpErrorMessage(error));
}
