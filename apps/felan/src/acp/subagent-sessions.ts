import type { AgentContext, StateUpdate, SubagentUpdate, ToolCallContent } from '@agentclientprotocol/sdk/unstable';
import type { Execution, SessionSnapshot } from '@felan-ai/session-protocol';
import type { SessionClient } from '../client/client.js';
import { listExecutions } from '../client/executions.js';
import { liveSnapshot } from './active-config.js';
import { accepted, DaemonRequestError, readCurrentDaemonHistory, readDaemonHistory } from './daemon-session.js';
import { AcpProtocolInteractions } from './protocol-interactions.js';
import { AcpProtocolUpdates } from './protocol-updates.js';
import { childConfigOptions } from './session-config.js';
import { AcpToolCallIdRegistry, sanitizeAcpErrorMessage } from './session-updates.js';

const MAX_WORK = 3;
const MAX_PENDING_LINKS = 32;
const RETRY_DELAY = 2_000;
interface ChildRow {
  sessionId: string;
  parent: string;
  executionId: string;
  title: string | null;
  description: string | null;
  phase: Execution['state'];
  attempt: string;
  idle: StateUpdate | undefined;
}

function childRow(row: Execution, root: string): ChildRow | undefined {
  const session = row.session;
  if (!session?.parent || session.root !== root || session.id === root) return;
  let idle: StateUpdate | undefined;
  switch (row.state) {
    case 'completed': idle = { state: 'idle', stopReason: 'end_turn' }; break;
    case 'cancelled': idle = { state: 'idle', stopReason: 'cancelled' }; break;
    case 'failed': idle = { state: 'idle', stopReason: 'error', error: { code: -32000,
      message: sanitizeAcpErrorMessage(row.result?.error ?? 'Subagent failed') } }; break;
  }
  return { sessionId: session.id, parent: session.parent, executionId: row.id, phase: row.state,
    title: row.label ?? null, description: row.description ?? null, attempt: row.completedAt ?? row.startedAt ?? row.createdAt ?? '', idle };
}

interface Child {
  row: ChildRow;
  present: boolean;
  tracked: boolean;
  published: Partial<Omit<SubagentUpdate, 'sessionId'>>;
  checkpoint?: AcpProtocolUpdates['checkpoint'];
  config?: string;
  finished?: string;
  failed?: string;
  stream?: { updates: AcpProtocolUpdates; interactions: AcpProtocolInteractions; rendered?: SessionSnapshot };
  needsCatchup?: boolean;
}

interface SubagentOptions {
  daemon: SessionClient;
  client: AgentContext;
  root: AcpProtocolUpdates;
  openedAt: number;
  rootInUse: (sessionId: string) => boolean;
  expose: (sessionId: string) => void;
  autoApproves: () => boolean;
  report: (error: unknown) => void;
}

export class AcpSubagentSessions {
  readonly #children = new Map<string, Child>();
  readonly #executions = new Map<string, Child>();
  readonly #links = new Map<string, { parent: string; toolCallId: string; content: ToolCallContent[] }>();
  readonly #owned = new Set<string>();
  readonly #work = new Map<string, Promise<void>>();
  readonly #lifetime = new AbortController();
  #generation: string | undefined;
  #listing: Promise<void> | undefined;
  #retry: ReturnType<typeof setTimeout> | undefined;
  #observable = false;
  #cancelWork = Promise.resolve();
  #cancelParent: string | undefined;

  constructor(private readonly options: SubagentOptions) {}

  handlesLegacy(sessionId: string): boolean { return !this.options.root.support.subagents && this.#owned.has(sessionId); }

  observe(): void {
    const { daemon, root } = this.options;
    if (this.#lifetime.signal.aborted) return;
    const snapshot = liveSnapshot(daemon, root.sessionId);
    if (root.support.subagents) {
      if (daemon.status !== 'ready' || !snapshot) {
        if (!this.#observable) return;
        this.#observable = false;
        this.#generation = undefined;
        for (const child of this.#children.values()) {
          delete child.failed;
          child.stream?.interactions.reconcile();
          if (child.stream) child.needsCatchup = true;
          if (child.tracked && child.published.state?.state !== 'idle') this.#publish(child, { state: { state: 'unknown' } });
        }
        return;
      }
      if (this.#observable) this.#reconcile();
    } else if (snapshot?.policy.effective !== 'acp-strict') return;
    const generation = snapshot?.executionsGeneration;
    if (daemon.status !== 'ready' || generation === undefined || this.#generation === generation || this.#listing || this.#retry
      || !daemon.capabilities?.operations.includes('executions.list')) return;
    // SessionClient notifies observers synchronously when a request starts.
    this.#listing = Promise.resolve().then(() => this.#list(generation)).finally(() => { this.#listing = undefined; this.observe(); });
  }

  async #list(generation: string): Promise<void> {
    const { daemon, root } = this.options;
    if (this.#lifetime.signal.aborted || daemon.status !== 'ready') return;
    if (!root.support.subagents) this.#generation = generation;
    try {
      const rows = await listExecutions({ request: (op, params, options) => {
        this.#lifetime.signal.throwIfAborted();
        return daemon.request(op, params, options);
      } }, root.sessionId);
      if (this.#lifetime.signal.aborted || daemon.status !== 'ready' || !liveSnapshot(daemon, root.sessionId)) return;
      if (root.support.subagents) {
        this.#generation = generation;
        this.#observable = true;
        this.#discover(rows);
      } else await this.#followLegacy(rows);
    } catch (error) {
      if (this.#lifetime.signal.aborted) return;
      this.options.report(error);
      if (root.support.subagents && daemon.status === 'ready') {
        this.#retry ??= setTimeout(() => { this.#retry = undefined; this.observe(); }, RETRY_DELAY);
        this.#retry.unref();
      }
    }
  }

  async #followLegacy(rows: Execution[]): Promise<void> {
    const { daemon, rootInUse } = this.options;
    const running = new Set(rows.flatMap(row => row.state === 'running' && row.session ? [row.session.id] : []));
    for (const id of this.#owned) if (!running.has(id)) await this.leaveLegacy(id);
    for (const id of running) {
      if (this.#lifetime.signal.aborted) return;
      if (daemon.readAttachment(id) || rootInUse(id)) continue;
      this.#owned.add(id);
      try { accepted(await daemon.attach(id)); }
      catch (error) { this.#owned.delete(id); throw error; }
      if (this.#lifetime.signal.aborted) await this.leaveLegacy(id);
    }
  }

  async leaveLegacy(sessionId: string): Promise<void> {
    if (this.handlesLegacy(sessionId)) await this.#detach(sessionId);
  }

  #discover(rows: Execution[]): void {
    const rootId = this.options.root.sessionId;
    const candidates = new Map<string, { row: ChildRow; tracked: boolean }>();
    for (const row of rows) {
      const child = childRow(row, rootId);
      if (child) candidates.set(child.sessionId, { row: child, tracked: !child.idle || Date.parse(row.completedAt ?? '') >= this.options.openedAt });
    }
    const visiting = new Set<string>();
    const expose = (id: string): Child | undefined => {
      const previous = this.#children.get(id);
      const candidate = candidates.get(id);
      if (!candidate) return previous;
      const { row, tracked } = candidate;
      if (previous) {
        if (row.parent !== previous.row.parent) return;
        previous.row = row;
        previous.present = true;
        previous.tracked ||= tracked;
        return previous;
      }
      if (visiting.has(id) || this.options.rootInUse(id)) return;
      visiting.add(id);
      const hasParent = row.parent === rootId || expose(row.parent) !== undefined;
      visiting.delete(id);
      if (!hasParent) return;
      const child: Child = { row, present: true, tracked, published: {} };
      this.#children.set(id, child);
      this.#executions.set(row.executionId, child);
      this.options.expose(id);
      this.options.root.outbox.send(row.parent, { sessionUpdate: 'subagent_update', sessionId: id,
        ...this.#patch(child, { title: row.title, description: row.description, ...this.#workState(child) }) });
      const link = this.#links.get(row.executionId);
      this.#links.delete(row.executionId);
      if (link?.parent === row.parent) this.#sendLink(id, link);
      return child;
    };
    for (const [id, candidate] of candidates) if (candidate.tracked || this.#children.has(id)) expose(id);
    for (const [id, child] of this.#children) {
      child.present = candidates.get(id)?.row.parent === child.row.parent;
      if (!child.present && child.tracked && child.published.state?.state !== 'idle') {
        this.#publish(child, { state: { state: 'unknown' } });
      }
    }
    this.#reconcile();
  }

  #workState(child: Child): Partial<SubagentUpdate> {
    if (!child.tracked) return {};
    if (child.row.phase === 'running') return { capabilities: { cancel: {} },
      state: { state: child.stream?.interactions.waitingForUser ? 'requires_action' : 'running' } };
    if (child.row.phase === 'queued') return { capabilities: null, state: null };
    return {};
  }

  #patch(child: Child, next: Partial<SubagentUpdate>): Partial<SubagentUpdate> {
    const patch: Partial<SubagentUpdate> = {};
    for (const key of ['title', 'description', 'cwd', 'capabilities', 'state'] as const) {
      const value = next[key];
      if (value === undefined || value === null && child.published[key] === undefined
        || JSON.stringify(value) === JSON.stringify(child.published[key])) continue;
      Object.assign(child.published, { [key]: value });
      Object.assign(patch, { [key]: value });
    }
    return patch;
  }

  #publish(child: Child, next: Partial<SubagentUpdate>): void {
    if (this.#lifetime.signal.aborted) return;
    const patch = this.#patch(child, next);
    if (Object.keys(patch).length) this.options.root.outbox.send(child.row.parent,
      { sessionUpdate: 'subagent_update', sessionId: child.row.sessionId, ...patch });
  }

  #reconcile(): void {
    const { daemon } = this.options;
    for (const [id, child] of this.#children) {
      if (!child.present) continue;
      const { row } = child;
      this.#publish(child, { title: row.title, description: row.description });
      if (!child.tracked) continue;
      if (!row.idle) {
        delete child.finished;
        this.#publish(child, this.#workState(child));
      }
      if (this.#work.has(id) || row.phase === 'queued' || child.finished === row.attempt || child.failed === this.#generation) continue;
      const snapshot = liveSnapshot(daemon, id);
      if (child.stream && snapshot && !child.needsCatchup) {
        this.#render(child, snapshot);
        if (row.idle) {
          if (snapshot.run.state === 'idle' || snapshot.run.state === 'interrupted') this.#start(child, () => this.#finish(child));
        } else {
          child.stream.interactions.reconcile();
          this.#publish(child, this.#workState(child));
        }
      } else if (child.stream && !snapshot) {
        child.stream.interactions.reconcile();
        child.needsCatchup = true;
        const status = daemon.readAttachment(id)?.state.status;
        if (!status || status === 'blocked') this.#start(child, async () => { await this.#detach(id); await this.#attach(child); });
      } else if (!daemon.readAttachment(id) || snapshot && this.#owned.has(id)) this.#start(child, () => this.#attach(child, snapshot));
    }
  }

  #start(child: Child, operation: () => Promise<void>): void {
    const id = child.row.sessionId;
    if (this.#work.size >= MAX_WORK || this.#cancelParent === id) return;
    const work = Promise.resolve().then(async () => {
      if (!this.#lifetime.signal.aborted) await operation();
    }).catch(async error => {
      if (this.#lifetime.signal.aborted) return;
      this.options.report(error);
      if (this.#generation !== undefined) child.failed = this.#generation;
      await this.#detach(id);
      if (child.row.idle) {
        this.#publish(child, { capabilities: null, state: child.row.idle });
        child.finished = child.row.attempt;
      }
    }).finally(() => { this.#work.delete(id); this.observe(); });
    this.#work.set(id, work);
  }

  async #attach(child: Child, snapshot?: SessionSnapshot): Promise<void> {
    const { daemon, client, root, report, autoApproves } = this.options;
    const { sessionId: id, parent } = child.row;
    this.#lifetime.signal.throwIfAborted();
    if (!snapshot) {
      this.#owned.add(id);
      snapshot = accepted(await daemon.attach(id)).snapshot;
    }
    if (this.#lifetime.signal.aborted) return;
    this.#publish(child, { cwd: snapshot.cwd });
    const updates = child.stream?.updates ?? new AcpProtocolUpdates(id, snapshot.cwd, root.outbox, new AcpToolCallIdRegistry(), root.support, root.plan,
      { parent, checkpoint: child.checkpoint, linkAgent: (executionId, toolCallId, content) => this.linkAgent(id, executionId, toolCallId, content) });
    try {
      let history;
      try { history = await readDaemonHistory(daemon, id, snapshot, this.#lifetime.signal); }
      catch (error) {
        if (!(error instanceof DaemonRequestError) || error.code !== 'resync_required') throw error;
        ({ snapshot, messages: history } = await readCurrentDaemonHistory(daemon, id, this.#lifetime.signal));
      }
      if (this.#lifetime.signal.aborted) return;
      await updates.replay(history);
    } catch (error) {
      if (this.#lifetime.signal.aborted || daemon.status !== 'ready') throw error;
      report(error);
      if (root.support.notices) updates.send({ sessionUpdate: 'notice', severity: 'warning', title: 'Some child history is unavailable' });
    }
    if (this.#lifetime.signal.aborted) return;
    child.stream ??= { updates, interactions: new AcpProtocolInteractions(daemon, id, client, updates, root.support.forms,
      report, () => false, () => false, autoApproves, () => {
        if (child.row.phase === 'running' && this.#observable) this.#publish(child, this.#workState(child));
        return root.outbox.flush();
      }) };
    child.needsCatchup = false;
  }

  #render(child: Child, snapshot: SessionSnapshot): void {
    const stream = child.stream!;
    if (snapshot === stream.rendered) return;
    stream.rendered = snapshot;
    this.#publish(child, { cwd: snapshot.cwd });
    const configOptions = childConfigOptions(snapshot);
    const fingerprint = JSON.stringify(configOptions);
    if (child.config !== fingerprint) {
      child.config = fingerprint;
      stream.updates.send({ sessionUpdate: 'config_option_update', configOptions });
    }
    stream.updates.observe(snapshot);
  }

  async #finish(child: Child): Promise<void> {
    const { row, stream } = child;
    await stream!.updates.flush();
    if (this.#lifetime.signal.aborted || !this.#observable || child.row.attempt !== row.attempt) return;
    if (!row.idle) return;
    this.#publish(child, { capabilities: null, state: row.idle });
    child.finished = row.attempt;
    await this.options.root.outbox.flush();
    await this.#detach(row.sessionId);
  }

  linkAgent(parent: string, executionId: string, toolCallId: string, content: ToolCallContent[]): string | undefined {
    if (this.#lifetime.signal.aborted || !this.options.root.support.subagents) return;
    const child = this.#executions.get(executionId);
    if (child) return child.row.parent === parent ? child.row.sessionId : undefined;
    if (JSON.stringify(content).length > 128 * 1024) return;
    if (this.#links.size >= MAX_PENDING_LINKS) this.#links.delete(this.#links.keys().next().value!);
    this.#links.set(executionId, { parent, toolCallId, content });
    return undefined;
  }

  #sendLink(sessionId: string, { parent, toolCallId, content }: { parent: string; toolCallId: string; content: ToolCallContent[] }): void {
    this.options.root.outbox.send(parent, { sessionUpdate: 'tool_call_update', toolCallId, content: [...content, { type: 'session', sessionId }] });
  }

  cancel(sessionId: string): Promise<void> {
    const work = this.#cancelWork.then(() => this.#cancel(sessionId));
    this.#cancelWork = work.catch(() => {});
    return work;
  }

  async #cancel(sessionId: string): Promise<void> {
    const { daemon, root } = this.options;
    const child = this.#children.get(sessionId);
    if (this.#lifetime.signal.aborted || !child?.present || child.row.phase !== 'running' || daemon.status !== 'ready') return;
    const { parent, executionId, attempt } = child.row;
    this.#cancelParent = parent;
    let temporary = false;
    try {
      await this.#work.get(parent);
      if (this.#lifetime.signal.aborted) return;
      // The daemon accepts execution cancellation only on the direct parent's attachment.
      if (parent !== root.sessionId && !liveSnapshot(daemon, parent)) {
        temporary = !daemon.readAttachment(parent);
        if (temporary) { this.#owned.add(parent); accepted(await daemon.attach(parent)); }
      }
      if (this.#lifetime.signal.aborted || child.row.phase !== 'running' || child.row.attempt !== attempt) return;
      const current = accepted(await daemon.request('executions.read', { executionId }, { session: parent }));
      if (current.state === 'running' && current.startedAt === attempt && !this.#lifetime.signal.aborted) {
        accepted(await daemon.request('executions.cancel', { executionId }, { session: parent }));
      }
    } finally {
      if (temporary) await this.#detach(parent);
      this.#cancelParent = undefined;
      this.observe();
    }
  }

  async #detach(id: string): Promise<void> {
    const child = this.#children.get(id);
    if (child?.stream) {
      child.stream.interactions.close();
      child.checkpoint = child.stream.updates.checkpoint;
      delete child.stream;
    }
    const { daemon, report } = this.options;
    if (this.#owned.delete(id) && daemon.readAttachment(id)) {
      try { await daemon.detach(id); }
      catch (error) { if (!this.#lifetime.signal.aborted) report(error); }
    }
  }

  stop(): void {
    this.#lifetime.abort();
    clearTimeout(this.#retry);
    this.#links.clear();
    for (const child of this.#children.values()) child.stream?.interactions.close();
  }

  async close(): Promise<void> {
    this.stop();
    await Promise.all([this.#listing, this.#cancelWork, ...this.#work.values()]);
    for (const id of this.#owned) await this.#detach(id);
  }
}
