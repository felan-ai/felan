import { AbsolutePathSchema, LIMITS, parseSchema, type Interaction, type InteractionAnswer, type SessionSnapshot } from '@felan-ai/session-protocol';
import type { VoiceToolCall, VoiceToolDefinition } from '../contracts.js';
import { accepted, listRecent, pendingQuestions, summarize, ToolError, voiceState, type Attachments, type VoiceSessionClient } from './client.js';
import { excerpt, messageText, sessionTitle } from './text.js';

const MAX_EXCERPTS = 20;
const sessionId = { type: 'string', description: 'Exact session ID. Omit to use the focused session.' } as const;
const explicitId = { type: 'string', description: 'Exact session ID; do not guess.' } as const;
const text = { type: 'string', description: 'The message to send to the session.' } as const;

type Property = { type: 'string'; description?: string; enum?: readonly string[] }
  | { type: 'integer'; minimum: number; maximum: number };

function define(name: string, description: string, properties: Record<string, Property>, required: string[] = []) {
  return { type: 'function' as const, name, description, parameters: { type: 'object', additionalProperties: false, properties, required } };
}

export const tools = [
  define('list_sessions', 'List recent sessions and their current state.', { query: { type: 'string', description: 'Optional search by title, ID or working directory.' } }),
  define('read_session', 'Read recent user and assistant excerpts, not tools or code.', { session_id: sessionId, limit: { type: 'integer', minimum: 1, maximum: MAX_EXCERPTS } }),
  define('create_session', 'Start a new session and make it the focus.', { text, cwd: { type: 'string', description: 'Absolute working directory. Defaults to the focused session’s directory, then this process’s directory.' }, title: { type: 'string' } }, ['text']),
  define('send_message', 'Send the user’s message to a session. Steers active work by default.', { session_id: sessionId, text, delivery: { type: 'string', enum: ['steer', 'follow_up'] } }, ['text']),
  define('answer_question', 'Answer an ordinary pending question with the user’s explicit answer. Read back the choice first. Leave destructive confirmations to Felan.', { session_id: sessionId, answer: { type: 'string' } }, ['answer']),
  define('cancel_run', 'Cancel the run in an explicitly identified session.', { session_id: explicitId }, ['session_id']),
  define('switch_model', 'Change the model for one session, not the global default.', { session_id: sessionId, model: { type: 'string', description: 'Model name or provider/model ID.' } }, ['model']),
  define('focus_session', 'Focus a session for subsequent commands without sending it anything.', { session_id: explicitId }, ['session_id']),
] as const satisfies readonly VoiceToolDefinition[];

function argumentsFor(call: VoiceToolCall): Record<string, unknown> {
  const tool = tools.find(item => item.name === call.name);
  if (!tool) throw new ToolError('Unknown voice tool.');
  let value: unknown;
  try { value = JSON.parse(call.arguments); } catch { throw new ToolError('Invalid tool arguments JSON.'); }
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new ToolError('Expected a JSON object for tool arguments.');
  const args = value as Record<string, unknown>;
  const { properties, required } = tool.parameters;
  if (Object.keys(args).some(key => !Object.hasOwn(properties, key)) || required.some(key => !Object.hasOwn(args, key))) {
    throw new ToolError('Missing required or unexpected tool arguments.');
  }
  for (const [key, value] of Object.entries(args)) {
    const schema = properties[key]!;
    if (schema.type === 'integer' ? typeof value !== 'number' || !Number.isInteger(value) || value < schema.minimum || value > schema.maximum
      : typeof value !== 'string' || (schema.enum !== undefined && !schema.enum.includes(value))) throw new ToolError(`Invalid ${key}.`);
  }
  return args;
}

function stringArg(args: Record<string, unknown>, key: string, maxBytes: number = LIMITS.instructionsBytes): string | undefined {
  if (!Object.hasOwn(args, key)) return undefined;
  const value = args[key];
  if (typeof value !== 'string' || (key !== 'answer' && key !== 'query' && !value.trim()) || Buffer.byteLength(value) > maxBytes || value.includes('\0')) {
    throw new ToolError(`Invalid ${key}.`);
  }
  return value;
}

const spoken = (value: string) => value.normalize('NFKC').toLowerCase().replace(/\s+/gu, ' ').trim().replace(/[.!?]+$/u, '').trimEnd();
const words = (value: string) => spoken(value).replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
const ordinalNames = ['first', 'second', 'third', 'fourth', 'fifth', 'sixth', 'seventh', 'eighth', 'ninth', 'tenth'];
const numberNames = ['one', 'two', 'three', 'four', 'five', 'six', 'seven', 'eight', 'nine', 'ten'];

function answerFor(interaction: Interaction, answer: string): InteractionAnswer {
  const { request } = interaction;
  const key = words(answer);
  const refuse = () => new ToolError('This question must be answered in Felan.');
  if (interaction.authority === 'local-console') throw refuse();
  switch (request.kind) {
    case 'input': return { kind: 'input', text: answer };
    case 'confirm': {
      if (['yes', 'yes please', 'confirm'].includes(key)) return { kind: 'confirm', confirmed: true };
      if (['no', 'no thanks', 'no thank you', 'decline'].includes(key)) return { kind: 'confirm', confirmed: false };
      throw new ToolError('Answer explicitly yes or no.', { choices: ['Yes', 'No'] });
    }
    case 'select': {
      const { choices } = request;
      const resolve = (part: string) => {
        const label = spoken(part);
        if (!label) return [];
        const exact = choices.filter(choice => spoken(choice.title) === label);
        if (exact.length) return exact;
        const option = label.replace(/^option /u, '');
        const ordinal = /^(\d+)(?:st|nd|rd|th)?$/u.exec(option)?.[1];
        const position = ordinal ? Number(ordinal) : Math.max(ordinalNames.indexOf(option), numberNames.indexOf(option)) + 1;
        if (position > 0 && position <= choices.length) return [choices[position - 1]!];
        const normalized = words(label);
        return choices.filter(choice => spoken(choice.id) === label || (normalized && words(choice.title).includes(normalized)));
      };
      const whole = resolve(answer);
      const resolved = whole.length || !request.multiple ? [whole] : answer.split(/\s*(?:,\s*(?:and\s+)?|\s+and\s+)\s*/iu).map(resolve);
      if (resolved.every(matches => matches.length === 1)) return { kind: 'select', choices: [...new Set(resolved.map(matches => matches[0]!.id))] };
      throw new ToolError('The answer did not identify a unique choice. Ask for the exact choice.', {
        choices: choices.slice(0, 20).map(choice => excerpt(choice.title, 80) || 'Unnamed choice'),
      });
    }
    default: throw refuse();
  }
}

function chooseModel(models: SessionSnapshot['catalog']['models'], query: string) {
  const ref = (model: typeof models[number]) => `${model.provider}/${model.id}`;
  const exact = models.filter(model => spoken(ref(model)) === spoken(query));
  const normalized = words(query);
  const named = models.filter(model => words(model.id) === normalized || words(model.label) === normalized);
  const matches = exact.length ? exact : named.length ? named : normalized
    ? models.filter(model => words(ref(model)).includes(normalized) || words(model.label).includes(normalized)) : [];
  if (matches.length !== 1) throw new ToolError(matches.length ? 'Model name is ambiguous.' : 'No available model matches.', {
    candidates: (matches.length ? matches : models).slice(0, 20).map(ref),
  });
  return matches[0]!;
}

async function readExcerpts(client: VoiceSessionClient, snapshot: SessionSnapshot, limit: number, signal: AbortSignal) {
  const excerpts: Array<{ role: 'user' | 'assistant'; text: string }> = [];
  let cursor: string | undefined;
  for (let page = 0; page < 3; page++) {
    signal.throwIfAborted();
    const reply = await client.request('session.history', { revision: snapshot.revision, branch: snapshot.branch, limit: MAX_EXCERPTS,
      ...(cursor ? { cursor } : {}) }, { session: snapshot.session });
    if (reply.outcome !== 'accepted' && reply.error.code === 'resync_required' && page !== 0) break;
    const history = reply.outcome !== 'accepted' && reply.error.code === 'resync_required' ? snapshot.history : accepted(reply);
    signal.throwIfAborted();
    for (let i = history.entries.length - 1; i >= 0 && excerpts.length < limit; i--) {
      const message = history.entries[i]!;
      if (message.role !== 'assistant' && message.role !== 'user') continue;
      const text = messageText(message, 400);
      if (text) excerpts.push({ role: message.role, text });
    }
    if (excerpts.length >= limit || !history.cursor || history.cursor === cursor) break;
    cursor = history.cursor;
  }
  return excerpts.reverse();
}

interface ToolContext {
  client: VoiceSessionClient;
  attachments: Attachments;
  cwd: string;
  focus(): string | undefined;
  setFocus(session: string): void;
  runStarted(snapshot: SessionSnapshot, runId: string): void;
}

export async function executeTool(context: ToolContext, call: VoiceToolCall, signal: AbortSignal) {
  const args = argumentsFor(call);
  signal.throwIfAborted();
  const { client, attachments } = context;
  const explicit = stringArg(args, 'session_id', LIMITS.idBytes);
  switch (call.name) {
    case 'list_sessions': {
      const query = stringArg(args, 'query')?.trim().toLowerCase();
      const entries = await listRecent(client, query ? 4 : 1, signal);
      return entries.filter(entry => !query || [entry.session, entry.title, entry.cwd].some(value => value.toLowerCase().includes(query)))
        .slice(0, 20).map(entry => {
          const live = attachments.read(entry.session);
          const { session, title, state, detail } = summarize(entry, live && live.revision >= entry.revision ? live : undefined);
          return { session_id: session, title, state, detail: detail ?? '' };
        });
    }
    case 'focus_session':
      context.setFocus(explicit!);
      return { session_id: explicit };
    case 'create_session': {
      const text = stringArg(args, 'text')!;
      const title = stringArg(args, 'title', 400);
      let cwd = stringArg(args, 'cwd', LIMITS.pathBytes);
      const focused = context.focus();
      if (!cwd) cwd = focused ? (await attachments.attach(focused)).cwd : context.cwd;
      try { cwd = parseSchema(AbsolutePathSchema, cwd); } catch { throw new ToolError('cwd must be an absolute working directory.'); }
      signal.throwIfAborted();
      const { sessionId } = accepted(await client.request('sessions.create', { cwd }));
      context.setFocus(sessionId);
      try {
        signal.throwIfAborted();
        const snapshot = await attachments.attach(sessionId);
        if (title) {
          signal.throwIfAborted();
          accepted(await client.request('session.rename', { name: title }, { session: sessionId }));
        }
        signal.throwIfAborted();
        const { runId } = accepted(await client.request('prompt', { text }, { session: sessionId }));
        context.runStarted(snapshot, runId);
        return { session_id: sessionId, title: sessionTitle(title ?? attachments.read(sessionId)?.title ?? snapshot.title) };
      } catch (error) {
        throw new ToolError(`Session created, but its setup or first message did not complete. ${error instanceof ToolError ? error.message : 'Inspect the session before retrying.'}`, { session_id: sessionId });
      }
    }
  }
  const session = explicit ?? context.focus();
  if (!session) throw new ToolError('No session is focused. Specify a session ID.');
  const body = stringArg(args, 'text');
  const answer = stringArg(args, 'answer');
  const model = stringArg(args, 'model');
  const snapshot = await attachments.attach(session);
  signal.throwIfAborted();
  const target = { session };
  switch (call.name) {
    case 'read_session': {
      const limit = typeof args.limit === 'number' ? args.limit : 8;
      return { session_id: session, messages: await readExcerpts(client, snapshot, limit, signal) };
    }
    case 'send_message': {
      const delivery = args.delivery === 'follow_up' ? 'follow_up' : 'steer';
      const op = voiceState(snapshot.run) === 'idle' ? 'prompt' : delivery;
      const result = accepted(await client.request(op, { text: body! }, target));
      if ('runId' in result) context.runStarted(snapshot, result.runId);
      return { session_id: session, delivery: op };
    }
    case 'answer_question': {
      const [question, other] = pendingQuestions(snapshot);
      if (!question) throw new ToolError('No question is waiting in this session.');
      if (other) throw new ToolError('Multiple questions are waiting. Answer them in Felan.');
      accepted(await client.request('interaction.answer', { interactionId: question.id, answer: answerFor(question, answer!) }, target));
      return { session_id: session, answered: true };
    }
    case 'cancel_run': {
      if (voiceState(snapshot.run) === 'idle' || !snapshot.run.id) throw new ToolError('No active run in that session.');
      accepted(await client.request('cancel', { runId: snapshot.run.id }, target));
      return { session_id: session, cancelled: true };
    }
    case 'switch_model': {
      const { provider, id } = chooseModel(snapshot.catalog.models, model!);
      accepted(await client.request('set_model', { provider, id }, target));
      return { session_id: session, model: `${provider}/${id}` };
    }
    default: throw new ToolError('Unknown voice tool.');
  }
}
