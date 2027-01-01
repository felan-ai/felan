import {
  CLIENT_ROW_LIMITS, LIMITS, parseClientCommandRequest, parseRemoteCommand,
  type ClientStoredHost, type ClientStoredRow, type ClientStoredSession, type RemoteCommand, type RemoteOperation, type Response,
  type SessionSnapshot, type TextStreamEvent,
} from '@felan-ai/session-protocol';
import { retryDelay, systemClock, type SessionClock } from './clock.js';
import { StoredCommands, commandFailure, commandId, storedWireError, type StoredPendingCommand } from './stored-commands.js';
import {
  atPosition, foldOpen, foldRows, foldText, historyCursor, historyMessages, readHistoryCursor, retainText, unavailableParts,
  type HistoryPage, type StoredFold, type UnavailablePart, type UnreadableRows,
} from './stored-snapshot.js';
import { StoredTimeline, type OlderPage, type OlderPosition, type StoredTimelineView } from './stored-timeline.js';
import { StoredWireError, type StoredSubscription, type StoredWire, type StoredWireErrorCode, type StoredWireHandlers } from './stored-wire.js';

export type { StoredPendingCommand } from './stored-commands.js';
export type { HistoryPage, UnavailablePart, UnreadableRows } from './stored-snapshot.js';
export type { StoredTimelineView } from './stored-timeline.js';

export interface StoredReaderState {
  readonly session: string;
  readonly status: 'opening' | 'live' | 'recovering' | 'blocked' | 'closed';
  readonly error?: StoredWireErrorCode;
  readonly snapshot?: SessionSnapshot;
  readonly cursor: number;
  readonly host?: ClientStoredHost;
  readonly stored?: ClientStoredSession;
  readonly partial: boolean;
  readonly unavailable: readonly UnavailablePart[];
  readonly unreadable: UnreadableRows;
  readonly operations: readonly RemoteOperation[];
  readonly readOnly?: 'offline' | 'revoked' | 'needs_update' | 'not_shared' | 'closed';
  readonly pending: readonly StoredPendingCommand[];
  readonly timeline?: StoredTimelineView;
}

const defaults = { refreshMs: 30_000, outcomesMs: 10_000, retryBaseMs: 250, retryMaxMs: 10_000 };
const historyRequests = 8;
const maxBuffered = 1_024;

export interface StoredReaderOptions {
  clock?: SessionClock;
  createId?: () => string;
  intervals?: Partial<typeof defaults>;
  timeline?: boolean;
}

type Events = Parameters<StoredWireHandlers['events']>[0];
type Buffered = { events: Events } | { text: TextStreamEvent };
type Listener = (state: StoredReaderState) => void;
type Changes = Partial<Omit<StoredReaderState, 'session' | 'error' | 'operations' | 'readOnly'>> & { error?: StoredWireErrorCode | undefined };

export class StoredSessionReader {
  private current: StoredReaderState;
  private readonly listeners = new Set<Listener>();
  private readonly abort = new AbortController();
  private readonly clock: SessionClock;
  private readonly intervals: typeof defaults;
  private readonly createId: () => string;
  private readonly commands: StoredCommands;
  private readonly timeline: StoredTimeline | undefined;
  private earlierWork: Promise<void> | undefined;
  private subscription: StoredSubscription | undefined;
  private startWork: Promise<void> | undefined;
  private cancelRetry: (() => void) | undefined;
  private cancelRefresh: (() => void) | undefined;
  private work: Promise<void> | undefined;
  private watching = false;
  private ready = false;
  private requested = false;
  private reopen = true;
  private retries = 0;
  private target = 0;
  private buffered: Buffered[] | undefined = [];
  private fold: StoredFold | undefined;

  constructor(private readonly wire: StoredWire, session: string, options: StoredReaderOptions = {}) {
    this.current = Object.freeze({ session, status: 'opening', cursor: 0, partial: false, unavailable: unavailableParts(false),
      unreadable: Object.freeze({ newer: false, invalid: false }), operations: Object.freeze([]), pending: Object.freeze([]) });
    this.clock = options.clock ?? systemClock;
    this.intervals = { ...defaults, ...options.intervals };
    this.createId = options.createId ?? (() => commandId(this.clock.now()));
    this.timeline = options.timeline ? new StoredTimeline() : undefined;
    this.commands = new StoredCommands(wire, this.clock, this.intervals.outcomesMs, this.intervals.retryBaseMs,
      this.abort.signal, pending => this.publish({ pending }));
  }

  get state(): StoredReaderState { return this.current; }

  subscribe(listener: Listener): () => void {
    if (!this.abort.signal.aborted) this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  }

  start(): Promise<void> {
    if (this.abort.signal.aborted) return Promise.resolve();
    if (this.startWork) return this.startWork;
    // Opening does not wait for the channel, which can be slow or blocked. The read after each join covers what was missed.
    this.subscription = this.wire.subscribe(this.state.session, {
      events: events => this.onEvents(events), text: text => this.onText(text),
      outcome: outcome => this.commands.onOutcome(outcome), status: status => { if (status === 'joined') void this.requestRead(); },
    });
    if (this.watching) this.subscription.setWatching(true);
    this.ready = true;
    this.scheduleRefresh();
    return this.startWork = this.requestRead();
  }

  setWatching(watching: boolean): void {
    if (this.abort.signal.aborted || this.watching === watching) return;
    this.watching = watching;
    this.subscription?.setWatching(watching);
    if (watching) this.scheduleRefresh();
    else this.clearRefresh();
  }

  async history({ cursor, limit = LIMITS.pageEntries }: { cursor: string; limit?: number }): Promise<HistoryPage> {
    const { signal } = this.abort;
    signal.throwIfAborted();
    const { snapshot } = this.state;
    if (!snapshot) throw new StoredWireError('unavailable');
    const { revision, branch } = snapshot;
    const position = readHistoryCursor(cursor);
    if (!position || position.before > revision + 1 || !Number.isSafeInteger(limit) || limit < 1) throw new StoredWireError('invalid_request');
    limit = Math.min(limit, CLIENT_ROW_LIMITS.before);
    const known = new Set(snapshot.history.entries.map(message => message.id));
    let { before, archived } = position;
    for (let request = 0; request < historyRequests && before > 1; request++) {
      const { rows, position, more } = await this.olderPage({ before, archived }, limit);
      ({ before, archived } = position);
      for (const message of this.state.snapshot?.history.entries ?? []) known.add(message.id);
      const { entries, unreadable } = historyMessages(rows, known);
      this.noteUnreadable(unreadable);
      if (entries.length || !more) return { revision, branch, entries, ...(more ? { cursor: historyCursor(before, archived) } : {}) };
    }
    return { revision, branch, entries: [], ...(before > 1 ? { cursor: historyCursor(before, archived) } : {}) };
  }

  loadEarlier(): Promise<void> {
    if (this.earlierWork) return this.earlierWork;
    const timeline = this.timeline;
    if (!timeline?.position) return Promise.resolve();
    const generation = timeline.generation;
    return this.earlierWork = Promise.resolve().then(async () => {
      const position = timeline.position;
      if (!position || generation !== timeline.generation) return;
      try {
        let page = await this.olderPage(position, CLIENT_ROW_LIMITS.before);
        if (generation !== timeline.generation) return;
        if (!page.rows.length && page.more && page.position.archived) {
          page = await this.olderPage(page.position, CLIENT_ROW_LIMITS.before);
          if (generation !== timeline.generation) return;
        }
        timeline.prepend(page);
        this.publishTimeline();
      } catch (error) {
        if (generation === timeline.generation) throw storedWireError(error);
      }
    }).finally(() => { this.earlierWork = undefined; });
  }

  offerRows(rows: readonly ClientStoredRow[]): void {
    if (this.abort.signal.aborted) return;
    if (this.timeline?.offer(rows, this.state.session)) this.publishTimeline();
  }

  private async olderPage({ before, archived }: OlderPosition, limit: number): Promise<OlderPage> {
    const { signal } = this.abort;
    signal.throwIfAborted();
    const { session } = this.state;
    const page = archived ? await this.wire.archive(session, before, { limit, signal }) : await this.wire.rowsBefore(session, before, { limit, signal });
    signal.throwIfAborted();
    const next = page.rows[0]?.seq;
    const crossArchive = !page.more && 'archived' in page && page.archived === true;
    if ((next !== undefined && next >= before) || (next === undefined && page.more)) throw new StoredWireError('invalid_request');
    before = next ?? before;
    return { rows: page.rows, position: { before, archived: archived || crossArchive }, more: (page.more || crossArchive) && before > 1 };
  }

  /** Sending a command again with the same `id` never runs it twice. */
  async send(command: RemoteCommand, { id = this.createId() }: { id?: string } = {}): Promise<Response> {
    if (!('session' in command) || !this.state.operations.includes(command.op)) {
      return commandFailure(id, 'unsupported_operation', 'This operation is not available for the stored session.');
    }
    if (command.session.toLowerCase() !== this.state.session.toLowerCase()) {
      return commandFailure(id, 'target_mismatch', 'The command belongs to another session.');
    }
    let validated: RemoteCommand;
    try { validated = parseRemoteCommand(command); }
    catch { return commandFailure(id, 'invalid_request', 'The stored session command is invalid.'); }
    return this.commands.send(id, validated);
  }

  async follow(id: string, command: RemoteCommand): Promise<Response> {
    if (!('session' in command) || command.session.toLowerCase() !== this.state.session.toLowerCase()) {
      return commandFailure(id, 'target_mismatch', 'The command belongs to another session.');
    }
    let validated: RemoteCommand;
    try { validated = parseClientCommandRequest({ id, command }).command; }
    catch { return commandFailure(id, 'invalid_request', 'The stored session command is invalid.'); }
    return this.commands.follow(id, validated);
  }

  retry(): Promise<void> {
    if (this.abort.signal.aborted) return Promise.resolve();
    if (!this.ready) return this.start();
    this.clearRetry();
    this.retries = 0;
    if (this.state.status === 'blocked') {
      this.reopen = true;
      this.publish({ status: 'recovering' });
    }
    return this.requestRead();
  }

  close(): void {
    if (this.abort.signal.aborted) return;
    this.abort.abort(new StoredWireError('unavailable'));
    this.clearRetry();
    this.clearRefresh();
    const subscription = this.subscription;
    this.subscription = undefined;
    this.buffered = undefined;
    this.commands.close();
    try { subscription?.close(); }
    finally {
      this.publish({ status: 'closed', error: undefined, pending: [] });
      this.listeners.clear();
    }
  }

  private publish(changes: Changes): void {
    if (this.abort.signal.aborted && changes.status !== 'closed') return;
    const { error, readOnly: _, ...next } = { ...this.state, ...changes };
    const { status, host, stored, snapshot } = next;
    const readOnly = status === 'closed' || snapshot?.state === 'closed' ? 'closed'
      : host && host.status !== 'online' ? host.status
      : stored?.shared === false || error === 'not_shared' ? 'not_shared'
      : error === 'host_offline' ? 'offline' : undefined;
    const capabilities = host?.capabilities;
    const operations: RemoteOperation[] = readOnly || !capabilities ? [] : [
      ...capabilities.operations.filter(op => op !== 'sessions.create'),
      ...(capabilities.workspaceOperations?.filter(op => op === 'session.move' || op === 'session.move.cancel') ?? []),
    ];
    this.current = Object.freeze({ ...next, operations: Object.freeze(operations), ...(error ? { error } : {}), ...(readOnly ? { readOnly } : {}) });
    for (const listener of [...this.listeners]) {
      try { listener(this.current); } catch { /* Listener failures must not stop the reader. */ }
    }
  }

  private onEvents(events: Events): void {
    if (this.abort.signal.aborted) return;
    if (this.buffered) { this.hold({ events }); return; }
    this.acceptEvents(events, !!this.work);
  }

  private hold(item: Buffered): void {
    if (this.buffered && this.buffered.length < maxBuffered) { this.buffered.push(item); return; }
    // A read after the open covers dropped events, and dropped text looks like a late join.
    this.buffered = [item];
    this.requested = true;
  }

  private acceptEvents({ seq, rows }: Events, reading: boolean): void {
    if (rows?.some(row => row.session.toLowerCase() !== this.state.session.toLowerCase())) return;
    const { cursor, status } = this.state;
    if (seq < cursor || (seq === cursor && rows?.length)) return;
    this.target = Math.max(this.target, seq);
    const fresh = rows?.filter(row => row.seq > cursor);
    if (!reading && status === 'live' && fresh?.length && fresh.at(-1)?.seq === seq &&
      fresh.every((row, i) => row.seq === cursor + i + 1)) {
      this.advance(fresh, seq);
    } else void this.requestRead();
  }

  private onText(text: TextStreamEvent): void {
    if (this.abort.signal.aborted || text.session.toLowerCase() !== this.state.session.toLowerCase()) return;
    if (this.buffered) { this.hold({ text }); return; }
    if (!this.fold || !this.state.snapshot) return;
    const next = foldText(this.state.snapshot, text);
    if (next === this.state.snapshot) return;
    this.fold = { ...this.fold, snapshot: { ...this.fold.snapshot, activeStreams: next.activeStreams,
      completionOnlyStreams: next.completionOnlyStreams } };
    this.publish({ snapshot: next });
  }

  private requestRead(): Promise<void> {
    if (this.abort.signal.aborted) return Promise.resolve();
    this.requested = true;
    if (!this.ready || this.state.status === 'blocked' || this.cancelRetry) return Promise.resolve();
    return this.work ??= Promise.resolve().then(() => this.drainReads()).finally(() => {
      this.work = undefined;
      if (this.requested) void this.requestRead();
    });
  }

  private async drainReads(): Promise<void> {
    while (this.requested && !this.abort.signal.aborted && this.state.status !== 'blocked' && !this.cancelRetry) {
      this.requested = false;
      try {
        if (this.reopen || this.target - this.state.cursor > CLIENT_ROW_LIMITS.after) await this.open();
        else await this.readAfter();
        this.retries = 0;
      } catch (error) {
        if (!this.abort.signal.aborted) this.fail(storedWireError(error).code);
      }
    }
  }

  private async open(): Promise<void> {
    this.buffered ??= [];
    const reply = await this.wire.open(this.state.session, { limit: CLIENT_ROW_LIMITS.open, signal: this.abort.signal });
    if (this.abort.signal.aborted) return;
    this.checkSession(reply.session);
    // A reply older than what is shown must not move the session back in time.
    if (reply.session.lastSeq < this.state.cursor) throw new StoredWireError('unavailable');
    const { fold, partial, before, snapshotRows } = foldOpen(reply);
    this.timeline?.open(snapshotRows, reply.page.rows, before, this.state.cursor);
    const current = this.state.snapshot;
    this.reopen = false;
    this.fold = current ? retainText(fold, current) : fold;
    this.show(reply.session.lastSeq, reply.session, reply.host, partial, !!this.timeline);
    const buffered = this.buffered;
    this.buffered = undefined;
    for (const item of buffered ?? []) {
      if (this.abort.signal.aborted) break;
      if ('events' in item) this.acceptEvents(item.events, false);
      else this.onText(item.text);
    }
  }

  private async readAfter(): Promise<void> {
    const { cursor, session } = this.state;
    const reply = await this.wire.rowsAfter(session, cursor, { limit: CLIENT_ROW_LIMITS.after, signal: this.abort.signal });
    if (this.abort.signal.aborted) return;
    this.checkSession(reply.session);
    if (reply.session.lastSeq - cursor > CLIENT_ROW_LIMITS.after) {
      this.reopen = this.requested = true;
      return;
    }
    const rows = reply.rows.filter(row => row.seq > cursor);
    if (rows.some((row, i) => row.seq !== cursor + i + 1 || row.session.toLowerCase() !== session.toLowerCase())) {
      throw new StoredWireError('invalid_request');
    }
    const next = rows.at(-1)?.seq ?? cursor;
    const more = reply.more || next < reply.session.lastSeq;
    if (next === cursor && more) {
      // Felan has archived the rows after the cursor, so only a new open can reach the present.
      this.reopen = this.requested = true;
      return;
    }
    this.advance(rows, next, reply.session, reply.host);
    if (more || (next > cursor && this.target > next)) this.requested = true;
  }

  private noteUnreadable(rows: UnreadableRows): void {
    const { unreadable } = this.state;
    const next = { newer: unreadable.newer || rows.newer, invalid: unreadable.invalid || rows.invalid };
    if (!this.fold || (next.newer === unreadable.newer && next.invalid === unreadable.invalid)) return;
    this.fold = { ...this.fold, unreadable: next };
    this.publish({ unreadable: next });
  }

  private checkSession(stored: ClientStoredSession): void {
    if (stored.session.toLowerCase() !== this.state.session.toLowerCase()) throw new StoredWireError('invalid_request');
  }

  private advance(rows: readonly ClientStoredRow[], cursor: number, stored?: ClientStoredSession, host?: ClientStoredHost): void {
    if (!this.fold) return;
    this.fold = foldRows(this.fold, rows);
    this.timeline?.advance(rows);
    this.show(cursor, stored, host, this.state.partial, !!this.timeline && rows.length > 0);
  }

  private timelineChanges(): Pick<Changes, 'timeline' | 'unreadable'> {
    if (!this.timeline || !this.fold) return {};
    const { timeline, unreadable } = this.timeline.view();
    const previous = this.fold.unreadable;
    this.fold = { ...this.fold, unreadable: { newer: previous.newer || unreadable.newer, invalid: previous.invalid || unreadable.invalid } };
    return { timeline, unreadable: this.fold.unreadable };
  }

  private publishTimeline(): void { this.publish(this.timelineChanges()); }

  private show(cursor: number, stored?: ClientStoredSession, host?: ClientStoredHost, partial = this.state.partial, updateTimeline = false): void {
    if (!this.fold) return;
    this.fold = atPosition(this.fold, cursor, stored);
    const changes = updateTimeline ? this.timelineChanges() : {};
    const { snapshot, modelKnown, unreadable } = this.fold;
    this.publish({ status: 'live', error: undefined, cursor, partial, snapshot, unavailable: unavailableParts(modelKnown), unreadable, ...(stored ? { stored } : {}), ...(host ? { host } : {}), ...changes });
  }

  private fail(error: StoredWireErrorCode): void {
    if (error !== 'unavailable' && error !== 'rate_limited') {
      this.publish({ status: 'blocked', error });
      return;
    }
    this.cancelRetry = this.clock.setTimeout(() => {
      this.cancelRetry = undefined;
      void this.requestRead();
    }, retryDelay(this.retries++, { baseMs: this.intervals.retryBaseMs, capMs: this.intervals.retryMaxMs }));
    this.publish({ status: 'recovering', error });
  }

  private clearRetry(): void {
    this.cancelRetry?.();
    this.cancelRetry = undefined;
  }

  private scheduleRefresh(): void {
    if (!this.watching || !this.ready || this.cancelRefresh || this.abort.signal.aborted) return;
    this.cancelRefresh = this.clock.setTimeout(() => {
      this.cancelRefresh = undefined;
      void this.requestRead();
      this.scheduleRefresh();
    }, this.intervals.refreshMs);
  }

  private clearRefresh(): void {
    this.cancelRefresh?.();
    this.cancelRefresh = undefined;
  }
}
