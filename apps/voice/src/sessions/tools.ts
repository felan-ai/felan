import { utf8Length } from '../utf8.js';
import { encodeAskUserFormAnswer, readAskUserForm, type AskUserQuestionAnswer } from '@felan-ai/ext-ask-user/data';
import { AbsolutePathSchema, LIMITS, parseSchema, type Interaction, type InteractionAnswer, type SessionSnapshot } from '@felan-ai/session-protocol';
import { LOCAL_HOST, localVoiceSession, voiceSessionKey, type VoiceFocusContext, type VoiceSessionRef, type VoiceToolCall,
  type VoiceToolDefinition, type VoiceTranscriptLine } from '../contracts.js';
import { accepted, listRecent, localSessionId, pendingQuestions, summarize, ToolError, voiceState, type Attachments, type VoiceSessionClient } from './client.js';
import { excerpt, rawMessageText, sessionTitle } from './text.js';
import { voiceQuestions, type VoiceQuestion } from './questions.js';
import { stripVoiceRequest, voiceRequest } from './voice-request.js';

const MAX_EXCERPTS = 20;
const sessionId = { type: 'string', description: 'Exact session ID. Omit to use the focused session.' } as const;
const explicitId = { type: 'string', description: 'Exact session ID; do not guess.' } as const;
const text = { type: 'string', description: 'The message to send to the session.' } as const;

export function routerSessionRef(session: string): VoiceSessionRef {
  return localVoiceSession(session);
}

export function routerSessionId(ref: VoiceSessionRef | undefined): string | undefined {
  return ref?.host === LOCAL_HOST ? ref.session : undefined;
}

type Property = { type: 'string'; description?: string; enum?: readonly string[]; maxLength?: number }
  | { type: 'integer'; minimum: number; maximum: number }
  | { type: 'array'; items: Property; minItems: number; maxItems?: number; uniqueItems?: boolean }
  | { type: 'object'; additionalProperties: false; properties: Record<string, Property>; required: string[]; oneOf?: { required: string[] }[] };

type QuestionAnswer = { question: number } & ({ choices: number[]; text?: never } | { text: string; choices?: never });
const answers: Property = { type: 'array', minItems: 1, maxItems: 4, items: { type: 'object', additionalProperties: false,
  properties: { question: { type: 'integer', minimum: 1, maximum: Number.MAX_SAFE_INTEGER },
    choices: { type: 'array', minItems: 1, maxItems: 20, uniqueItems: true, items: { type: 'integer', minimum: 1, maximum: Number.MAX_SAFE_INTEGER } },
    text: { type: 'string', maxLength: LIMITS.instructionsBytes, description: `Written answer, at most ${LIMITS.instructionsBytes} UTF-8 bytes.` } },
  required: ['question'], oneOf: [{ required: ['choices'] }, { required: ['text'] }],
} };

function define(name: string, description: string, properties: Record<string, Property>, required: string[] = []) {
  return { type: 'function' as const, name, description, parameters: { type: 'object' as const, additionalProperties: false as const, properties, required } };
}

export const tools = [
  define('list_sessions', 'List recent sessions and their current state.', { query: { type: 'string', description: 'Optional search by title, ID or working directory.' } }),
  define('read_session', 'Read recent user and assistant excerpts, not tools or code.', { session_id: sessionId, limit: { type: 'integer', minimum: 1, maximum: MAX_EXCERPTS } }),
  define('create_session', 'Start a new session and make it the focus.', { text, cwd: { type: 'string', description: 'Absolute working directory. Defaults to the focused session’s directory, then this process’s directory.' }, title: { type: 'string' } }, ['text']),
  define('send_message', 'Send the user’s message to a session. Steers active work by default.', { session_id: sessionId, text, delivery: { type: 'string', enum: ['steer', 'follow_up'] } }, ['text']),
  define('read_question', 'Read the waiting question in a session with every option numbered. Call it before answer_question.', { session_id: sessionId }),
  define('answer_question', "Answer the waiting question with the user's explicit choice. Use option numbers from read_question; use text only for a written answer. For several questions, answer the ones the user answered; the others are skipped. Read back the choice first. Leave destructive confirmations to Felan.", { session_id: sessionId, answers }, ['answers']),
  define('cancel_run', 'Cancel the run in an explicitly identified session.', { session_id: explicitId }, ['session_id']),
  define('switch_model', 'Change the model for one session, not the global default.', { session_id: sessionId, model: { type: 'string', description: 'Model name or provider/model ID.' } }, ['model']),
  define('focus_session', 'Focus a session for subsequent commands without sending it anything.', { session_id: explicitId }, ['session_id']),
] as const satisfies readonly VoiceToolDefinition[];

function validateProperty(value: unknown, schema: Property, key: string): void {
  const invalid = () => { throw new ToolError(`Invalid ${key}.`); };
  switch (schema.type) {
    case 'string':
      if (typeof value !== 'string' || schema.enum !== undefined && !schema.enum.includes(value)
        || typeof value === 'string' && (value.includes('\0') || utf8Length(value) > (schema.maxLength ?? LIMITS.instructionsBytes))) invalid();
      break;
    case 'integer':
      if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < schema.minimum || value > schema.maximum) invalid();
      break;
    case 'array':
      if (!Array.isArray(value)) return invalid();
      if (value.length < schema.minItems || schema.maxItems !== undefined && value.length > schema.maxItems) invalid();
      if (schema.uniqueItems && new Set(value).size !== value.length) throw new ToolError(`Use unique option numbers in ${key}.`);
      for (const [index, item] of value.entries()) validateProperty(item, schema.items, `${key}[${index}]`);
      break;
    case 'object': {
      if (!value || typeof value !== 'object' || Array.isArray(value)) return invalid();
      const object = value as Record<string, unknown>;
      if (Object.keys(object).some(name => !Object.hasOwn(schema.properties, name)) || schema.required.some(name => !Object.hasOwn(object, name))) {
        throw new ToolError(`Missing required or unexpected ${key}.`);
      }
      if (schema.oneOf && schema.oneOf.filter(option => option.required.every(name => Object.hasOwn(object, name))).length !== 1) {
        throw new ToolError(`Provide exactly one of choices or text for ${key}.`);
      }
      for (const [name, item] of Object.entries(object)) validateProperty(item, schema.properties[name]!, `${key}.${name}`);
    }
  }
}

function argumentsFor(call: VoiceToolCall): Record<string, unknown> {
  const tool = tools.find(item => item.name === call.name);
  if (!tool) throw new ToolError('Unknown voice tool.');
  let value: unknown;
  try { value = JSON.parse(call.arguments); } catch { throw new ToolError('Invalid tool arguments JSON.'); }
  validateProperty(value, tool.parameters, 'tool arguments');
  return value as Record<string, unknown>;
}

function stringArg(args: Record<string, unknown>, key: string, maxBytes: number = LIMITS.instructionsBytes): string | undefined {
  if (!Object.hasOwn(args, key)) return undefined;
  const value = args[key];
  if (typeof value !== 'string' || (key !== 'query' && !value.trim()) || utf8Length(value) > maxBytes || value.includes('\0')) {
    throw new ToolError(`Invalid ${key}.`);
  }
  return value;
}

const spoken = (value: string) => value.normalize('NFKC').toLowerCase().replace(/\s+/gu, ' ').trim().replace(/[.!?]+$/u, '').trimEnd();
const words = (value: string) => spoken(value).replace(/[^\p{L}\p{N}]+/gu, ' ').trim();

function answerFor(interaction: Interaction, questions: VoiceQuestion[], answers: QuestionAnswer[]): InteractionAnswer {
  const { request } = interaction;
  const seen = new Set<number>();
  for (const answer of answers) {
    const question = questions.find(question => question.number === answer.question);
    if (!question) throw new ToolError(`Unknown question ${answer.question}. Use question numbers from read_question.`);
    if (seen.has(answer.question)) throw new ToolError(`Duplicate answer for question ${answer.question}. Answer each question once.`);
    seen.add(answer.question);
    const choices = question.options?.map(option => `${option.number}. ${option.title}`) ?? [];
    if (answer.choices) {
      if (!question.options?.length) throw new ToolError(`Question ${answer.question} requires a written answer. Ask the user what to write.`);
      if (answer.choices.some(number => !question.options?.some(option => option.number === number))) {
        throw new ToolError(`Question ${answer.question}: Ask the user to choose a listed option number from read_question. Other options must be answered in Felan.`, { choices });
      }
      if (!question.multiple && answer.choices.length !== 1) {
        throw new ToolError(`Question ${answer.question}: Ask the user to choose exactly one option.`, { choices });
      }
    } else if (!question.text && request.kind !== 'confirm') {
      throw new ToolError(`Question ${answer.question}: A written answer is not allowed. Ask the user to choose a listed option.`, { choices });
    }
  }
  const answer = answers[0]!;
  switch (request.kind) {
    case 'input': return { kind: 'input', text: answer.text! };
    case 'select': return { kind: 'select', choices: answer.choices!.map(number => request.choices[number - 1]!.id) };
    case 'confirm': {
      if (answer.choices) return { kind: 'confirm', confirmed: answer.choices[0] === 1 };
      const key = words(answer.text!);
      if (['yes', 'yes please', 'confirm'].includes(key)) return { kind: 'confirm', confirmed: true };
      if (['no', 'no thanks', 'no thank you', 'decline'].includes(key)) return { kind: 'confirm', confirmed: false };
      throw new ToolError('Answer explicitly yes or no.', { choices: ['Yes', 'No'] });
    }
    case 'form': {
      const response: AskUserQuestionAnswer[] = readAskUserForm(request.form)!.map((question, index) => {
        const answer = answers.find(answer => answer.question === index + 1);
        return { questionId: question.id, response: !answer ? null : answer.choices
          ? { kind: 'selection', selections: answer.choices.map(number => question.options[number - 1]!.title) }
          : { kind: 'freeform', text: answer.text! } };
      });
      try { return encodeAskUserFormAnswer(request.form, response); }
      catch (error) { throw new ToolError(excerpt(error instanceof Error ? error.message : 'Ask the user for a non-empty answer.', 240)); }
    }
    default: throw new ToolError('This question must be answered in Felan.');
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

async function* historyMessages(client: VoiceSessionClient, snapshot: SessionSnapshot, signal: AbortSignal) {
  let cursor: string | undefined;
  for (let page = 0; page < 3; page++) {
    signal.throwIfAborted();
    const reply = await client.request('session.history', { revision: snapshot.revision, branch: snapshot.branch, limit: MAX_EXCERPTS,
      ...(cursor ? { cursor } : {}) }, { session: snapshot.session });
    if (reply.outcome !== 'accepted' && reply.error.code === 'resync_required' && page !== 0) break;
    const history = reply.outcome !== 'accepted' && reply.error.code === 'resync_required' ? snapshot.history : accepted(reply);
    signal.throwIfAborted();
    for (let i = history.entries.length - 1; i >= 0; i--) {
      const message = history.entries[i]!;
      if (message.role !== 'assistant' && message.role !== 'user') continue;
      yield { role: message.role, text: message.role === 'user' ? stripVoiceRequest(rawMessageText(message)) : rawMessageText(message) };
    }
    if (!history.cursor || history.cursor === cursor) break;
    cursor = history.cursor;
  }
}

async function readExcerpts(client: VoiceSessionClient, snapshot: SessionSnapshot, limit: number, signal: AbortSignal) {
  const excerpts: Array<{ role: 'user' | 'assistant'; text: string }> = [];
  for await (const message of historyMessages(client, snapshot, signal)) {
    const text = excerpt(message.text, 400);
    if (text) excerpts.push({ role: message.role, text });
    if (excerpts.length >= limit) break;
  }
  return excerpts.reverse();
}

export async function readFocusContext(client: VoiceSessionClient, snapshot: SessionSnapshot, signal: AbortSignal): Promise<VoiceFocusContext> {
  const context = { ref: localVoiceSession(snapshot.session), title: sessionTitle(snapshot.title) };
  let answer = '';
  for await (const message of historyMessages(client, snapshot, signal)) {
    if (message.role === 'assistant') { answer ||= excerpt(message.text, 2400); continue; }
    const ask = excerpt(message.text, 1200);
    return { ...context, ...(ask ? { ask } : {}), ...(answer ? { answer } : {}) };
  }
  return { ...context, ...(answer ? { answer } : {}) };
}

interface ToolContext {
  client: VoiceSessionClient;
  attachments: Attachments;
  cwd: string;
  fullFraming: Map<string, number>;
  questionReads: Map<string, string>;
  now(): number;
  transcript: readonly VoiceTranscriptLine[] | undefined;
  focus(): VoiceSessionRef | undefined;
  setFocus(ref: VoiceSessionRef): void;
  runStarted(snapshot: SessionSnapshot, runId: string): void;
}

function requestFor(context: ToolContext, ref: VoiceSessionRef, text: string) {
  const last = context.fullFraming.get(voiceSessionKey(ref));
  const full = last === undefined || context.now() - last >= 30 * 60_000;
  return { text: voiceRequest(text, full, context.transcript), full };
}

export async function executeTool(context: ToolContext, call: VoiceToolCall, signal: AbortSignal) {
  const args = argumentsFor(call);
  signal.throwIfAborted();
  const { client, attachments } = context;
  const explicitId = stringArg(args, 'session_id', LIMITS.idBytes);
  const explicit = explicitId === undefined ? undefined : routerSessionRef(explicitId);
  switch (call.name) {
    case 'list_sessions': {
      const query = stringArg(args, 'query')?.trim().toLowerCase();
      const entries = await listRecent(client, query ? 4 : 1, signal);
      return entries.filter(entry => !query || [entry.session, entry.title, entry.cwd].some(value => value.toLowerCase().includes(query)))
        .slice(0, 20).map(entry => {
          const live = attachments.read(localVoiceSession(entry.session));
          const { ref, title, state, detail } = summarize(entry, live && live.revision >= entry.revision ? live : undefined);
          return { session_id: routerSessionId(ref), title, state, detail: detail ?? '' };
        });
    }
    case 'focus_session':
      context.setFocus(explicit!);
      return { session_id: routerSessionId(explicit) };
    case 'create_session': {
      const text = stringArg(args, 'text')!;
      const title = stringArg(args, 'title', 400);
      let cwd = stringArg(args, 'cwd', LIMITS.pathBytes);
      const focused = context.focus();
      if (!cwd) cwd = focused ? (await attachments.attach(focused)).cwd : context.cwd;
      try { cwd = parseSchema(AbsolutePathSchema, cwd); } catch { throw new ToolError('cwd must be an absolute working directory.'); }
      signal.throwIfAborted();
      const { sessionId } = accepted(await client.request('sessions.create', { cwd }));
      const ref = localVoiceSession(sessionId);
      const session = localSessionId(ref);
      context.setFocus(ref);
      try {
        signal.throwIfAborted();
        const snapshot = await attachments.attach(ref);
        if (title) {
          signal.throwIfAborted();
          accepted(await client.request('session.rename', { name: title }, { session }));
        }
        signal.throwIfAborted();
        const request = requestFor(context, ref, text);
        const { runId } = accepted(await client.request('prompt', { text: request.text }, { session }));
        if (request.full) context.fullFraming.set(voiceSessionKey(ref), context.now());
        context.runStarted(snapshot, runId);
        return { session_id: routerSessionId(ref), title: sessionTitle(title ?? attachments.read(ref)?.title ?? snapshot.title) };
      } catch (error) {
        throw new ToolError(`Session created, but its setup or first message did not complete. ${error instanceof ToolError ? error.message : 'Inspect the session before retrying.'}`, { session_id: routerSessionId(ref)! });
      }
    }
  }
  const ref = explicit ?? context.focus();
  if (!ref) throw new ToolError('No session is focused. Specify a session ID.');
  const session = localSessionId(ref);
  const key = voiceSessionKey(ref);
  const body = stringArg(args, 'text');
  const model = stringArg(args, 'model');
  const snapshot = await attachments.attach(ref);
  signal.throwIfAborted();
  const target = { session };
  switch (call.name) {
    case 'read_session': {
      const limit = typeof args.limit === 'number' ? args.limit : 8;
      return { session_id: routerSessionId(ref), messages: await readExcerpts(client, snapshot, limit, signal) };
    }
    case 'send_message': {
      const delivery = args.delivery === 'follow_up' ? 'follow_up' : 'steer';
      const op = voiceState(snapshot.run) === 'idle' ? 'prompt' : delivery;
      const request = requestFor(context, ref, body!);
      const result = accepted(await client.request(op, { text: request.text }, target));
      if (request.full) context.fullFraming.set(key, context.now());
      if ('runId' in result) context.runStarted(snapshot, result.runId);
      return { session_id: routerSessionId(ref), delivery: op };
    }
    case 'read_question': case 'answer_question': {
      const [question, other] = pendingQuestions(snapshot);
      if (!question) throw new ToolError('No question is waiting in this session.');
      if (other) throw new ToolError('Multiple questions are waiting. Answer them in Felan.');
      const questions = voiceQuestions(question);
      if (!questions) throw new ToolError('This question must be answered in Felan.');
      if (call.name === 'read_question') {
        context.questionReads.set(key, question.id);
        return { session_id: routerSessionId(ref), questions };
      }
      const read = context.questionReads.get(key);
      if (read !== undefined && read !== question.id) throw new ToolError('The waiting question changed. Call read_question again and ask the user to confirm the new choice.');
      accepted(await client.request('interaction.answer', { interactionId: question.id, answer: answerFor(question, questions, args.answers as QuestionAnswer[]) }, target));
      return { session_id: routerSessionId(ref), answered: true };
    }
    case 'cancel_run': {
      if (voiceState(snapshot.run) === 'idle' || !snapshot.run.id) throw new ToolError('No active run in that session.');
      accepted(await client.request('cancel', { runId: snapshot.run.id }, target));
      return { session_id: routerSessionId(ref), cancelled: true };
    }
    case 'switch_model': {
      const { provider, id } = chooseModel(snapshot.catalog.models, model!);
      accepted(await client.request('set_model', { provider, id }, target));
      return { session_id: routerSessionId(ref), model: `${provider}/${id}` };
    }
    default: throw new ToolError('Unknown voice tool.');
  }
}
