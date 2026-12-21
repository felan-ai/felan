import { ASK_USER_FORM_HINT, type AskUserQuestion } from '@felan-ai/ext-ask-user/data';
import { parseUiForm, validateInteractionAnswer, type Interaction, type Message, type OperationParams, type OperationResult,
  type ResponseFor, type SessionSnapshot, type StopReason, type UiField } from '@felan-ai/session-protocol';
import type { VoiceSessions, VoiceTranscriptLine } from '../../src/contracts.js';
import type { VoiceSessionClient } from '../../src/sessions/client.js';
function snapshot(revision = 0): SessionSnapshot {
  return { session: 'session', root: 'session', revision, cwd: '/fixture', title: 'fixture', state: 'open', residency: 'warm',
    branch: 'branch', history: { revision, branch: 'branch', entries: [] }, model: { provider: 'fixture', id: 'fixture' }, thinking: 'off',
    queue: [], run: { state: 'idle' }, catalog: { tools: [], commands: [], models: [] }, policy: { effective: 'host-default', generation: 0 },
    interactions: [], children: [], processes: [], tools: [], presentation: [], activeStreams: [], completionOnlyStreams: [] };
}

export const reply = <T>(result: T) => ({ v: 1 as const, re: 'request', outcome: 'accepted' as const, result });

export function message(id: string, role: Message['role'], text: string, reason?: StopReason): Message {
  return { id, entryId: id, role, content: [{ type: 'text', text }], timestamp: Date.now(), ...(reason ? { details: { felanMessage: {
    kind: 'assistant', timestamp: Date.now(), api: 'offline', provider: 'offline', model: 'fixture', stopReason: reason,
    usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
  } } } : {}) };
}

export function interaction(session: string, id: string, request: Interaction['request'], createdAt = Date.now()): Interaction {
  return { id, scope: { kind: 'session', root: session, session }, request, state: 'waiting', createdAt };
}

export function askUserQuestion(data: Partial<AskUserQuestion> = {}): AskUserQuestion {
  return { id: 'database', header: 'Database', question: 'Which database should we use?',
    options: [{ title: 'PostgreSQL', description: 'A separate server' }, { title: 'SQLite' }],
    allowMultiple: false, allowFreeform: false, allowComment: false, ...data };
}

export function askUserForm(questions: readonly AskUserQuestion[]) {
  const wizard = questions.length > 1;
  const fields: UiField[] = [];
  for (const [index, question] of questions.entries()) {
    const choices = question.options.length > 0;
    const mode = wizard || choices && question.allowFreeform;
    const label = `Question ${index + 1}`;
    if (mode) fields.push({ id: `${question.id}.mode`, kind: 'enum', label: `${label}: Answer type`, required: true, options: [
      ...(choices ? [{ id: 'selection', label: 'Choose listed options' }] : []),
      ...(question.allowFreeform ? [{ id: 'freeform', label: 'Write an answer' }] : []),
      ...(wizard ? [{ id: 'skip', label: 'Skip this question' }] : []),
    ] });
    if (choices) {
      const options = question.options.map((option, index) => ({ id: `option${index + 1}`, label: option.title }));
      const selection = { id: `${question.id}.selection`, label: `${label}: Listed options`, required: !mode, options };
      fields.push(question.allowMultiple ? { ...selection, kind: 'multi_select', maxSelections: options.length } : { ...selection, kind: 'enum' });
    }
    if (question.allowFreeform) fields.push({ id: `${question.id}.text`, kind: 'string', label: `${label}: Written answer`,
      required: !mode && !choices, multiline: true, maxLength: 32 * 1024 });
    if (choices && question.allowComment) fields.push({ id: `${question.id}.comment`, kind: 'string', label: `${label}: Optional comment on listed options`,
      required: false, multiline: true, maxLength: 32 * 1024 });
  }
  return parseUiForm({ title: wizard ? `Answer ${questions.length} questions` : 'Answer question', fallback: 'Answer the questions or cancel.',
    hint: { ...ASK_USER_FORM_HINT, data: { questions: questions.map(question => ({ ...question, options: question.options.map(option => ({ ...option })) })) } },
    input: { fields }, actions: [{ id: 'submit', label: 'Submit answers', target: 'element', outcome: 'submit' },
      { id: 'cancel', label: 'Cancel', target: 'element', outcome: 'cancel' }] });
}

export function call(voice: VoiceSessions, name: string, args: object, signal = new AbortController().signal, transcript?: readonly VoiceTranscriptLine[]) {
  return voice.execute({ name, arguments: JSON.stringify(args), callId: 'call' }, signal, transcript).then(text => JSON.parse(text));
}

export class FakeSessionClient implements VoiceSessionClient {
  readonly sessions = new Map<string, SessionSnapshot>();
  readonly activity = new Map<string, number>();
  readonly bindings = new Set<string>();
  readonly detached: string[] = [];
  readonly attached: string[] = [];
  readonly requests: { op: string; params: object; session: string | undefined }[] = [];
  readonly older = new Map<string, OperationResult<'session.history'>>();
  offline = false;
  denyPrompt = false;
  finishImmediately = false;
  peak = 0;
  private nextSession = 0;
  private nextRun = 0;

  add(session: string, data: Partial<SessionSnapshot> = {}, lastActivity = this.activity.size + 1): SessionSnapshot {
    const state = { ...snapshot(1), session, root: session, ...data };
    this.sessions.set(session, state);
    this.activity.set(session, lastActivity);
    return state;
  }

  update(session: string, data: Partial<SessionSnapshot>): void {
    const state = this.sessions.get(session)!;
    this.sessions.set(session, { ...state, revision: state.revision + 1, ...data });
  }

  readAttachment(session: string) {
    if (this.bindings.has(session)) return { state: { status: this.offline ? 'disconnected' : 'live', snapshot: this.sessions.get(session) } };
  }

  async attach(session: string): Promise<ResponseFor<'attach'>> {
    const state = this.sessions.get(session);
    if (!state || this.bindings.has(session)) throw new Error('Cannot attach');
    this.bindings.add(session);
    this.attached.push(session);
    this.peak = Math.max(this.peak, this.bindings.size);
    return reply({ attachmentId: session, snapshot: state });
  }

  async detach(session: string): Promise<ResponseFor<'detach'>> {
    this.bindings.delete(session);
    this.detached.push(session);
    return reply({});
  }

  async request<O extends Parameters<VoiceSessionClient['request']>[0]>(op: O, params: Parameters<VoiceSessionClient['request']>[1], options?: { session?: string }): Promise<ResponseFor<O>> {
    const session = options?.session;
    this.requests.push({ op, params, session });
    if (this.offline) throw new Error('Daemon disconnected');
    if (session && !this.bindings.has(session)) throw new Error('Not attached');
    return this.handle(op, params, session) as ResponseFor<O>;
  }

  private handle(op: string, params: object, session?: string) {
    const state = session ? this.sessions.get(session)! : undefined;
    switch (op) {
      case 'sessions.list': {
        const { limit, cursor } = params as { limit: number; cursor?: string };
        const offset = Number(cursor ?? 0);
        const all = [...this.sessions.values()].map(item => ({ ...item, lastActivity: this.activity.get(item.session)! }))
          .sort((a, b) => b.lastActivity - a.lastActivity);
        return reply({ entries: all.slice(offset, offset + limit), ...(offset + limit < all.length ? { cursor: String(offset + limit) } : {}) });
      }
      case 'sessions.create': {
        const sessionId = `created-${++this.nextSession}`;
        this.add(sessionId, { cwd: (params as { cwd: string }).cwd });
        return reply({ sessionId });
      }
      case 'session.rename': this.update(session!, { title: (params as { name: string }).name }); return reply({});
      case 'session.history': return reply(this.older.get((params as { cursor?: string }).cursor ?? '') ?? state!.history);
      case 'prompt': {
        if (this.denyPrompt) return { v: 1, re: 'request', outcome: 'rejected', error: { code: 'busy', message: 'Try again later.', retryable: false } };
        const runId = `run-${++this.nextRun}`;
        const entries = [...state!.history.entries, message(`${runId}-user`, 'user', (params as { text: string }).text)];
        if (this.finishImmediately) entries.push(message(`${runId}-assistant`, 'assistant', 'Fast result.'));
        this.update(session!, { run: { id: runId, state: this.finishImmediately ? 'idle' : 'running' }, history: { ...state!.history, entries } });
        return reply({ runId });
      }
      case 'steer': case 'follow_up': return reply({ itemId: 'queued' });
      case 'interaction.answer': {
        const { interactionId, answer } = params as OperationParams<'interaction.answer'>;
        const question = state!.interactions.find(item => item.id === interactionId)!;
        validateInteractionAnswer(question, answer);
        this.update(session!, { interactions: state!.interactions.filter(item => item.id !== interactionId) });
        return reply({});
      }
      case 'cancel': case 'set_model': return reply({});
      default: throw new Error(`Unexpected operation: ${op}`);
    }
  }
}
