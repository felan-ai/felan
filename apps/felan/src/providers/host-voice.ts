import { createHash } from 'node:crypto';
import type { AssistantMessage, Context, ModelRuntime } from '@felan-ai/agent-core';
import type { HostVoice } from '@felan-ai/daemon/session-runtime';
import { HostVoiceRouteResultSchema, assertJson, parseSchema, type HostVoiceRouteParams, type HostVoiceRouteResult, type JsonValue } from '@felan-ai/session-protocol';

const PROVIDER = 'openai-codex';
const MODEL = 'gpt-live-1.1-codex';
const BASE_URL = 'https://chatgpt.com/backend-api/codex';
const SIGN_IN = 'Sign in to OpenAI Codex with /login to use GPT-Live.';
const INVALID_ANSWER = 'GPT-Live returned an invalid answer';
const ROUTER_FAILED = 'The voice router could not answer.';
const MAX_SDP_BYTES = 64 * 1024;
const VOICES = [
  'juniper', 'maple', 'spruce', 'ember', 'vale', 'breeze', 'arbor', 'sol', 'cove', 'marin', 'aube', 'bubbie', 'haetsal',
  'hanul', 'himari', 'leher', 'miko', 'neer', 'porto', 'rindo', 'rio', 'rivage', 'selva', 'sonna', 'tinta', 'viola',
];
const ROUTER_PREFERENCES = ['gpt-6.1-sol', 'gpt-6.2-sol', 'gpt-6-sol'];

export function createHostVoice(options: {
  readonly models: Pick<ModelRuntime, 'isUsingSubscription' | 'getAuth' | 'getAvailable' | 'completeSimple'>;
  readonly fetch?: typeof fetch;
  readonly timeoutMs?: number;
}): HostVoice {
  return {
    async models(signal) {
      if (signal?.aborted) throw new Error('GPT-Live availability check was cancelled.');
      let available: boolean;
      try { available = options.models.isUsingSubscription(PROVIDER); }
      catch { throw new Error('GPT-Live availability could not be checked.'); }
      return { models: [{ provider: PROVIDER, id: MODEL, label: 'GPT-Live', login: 'Codex · ChatGPT login', billing: 'plan', available,
        ...(available ? {} : { reason: SIGN_IN }), voices: [...VOICES], defaultVoice: 'cove' }] };
    },
    async connect(params, signal) {
      if (params.provider !== PROVIDER || params.model !== MODEL) throw new Error('Unknown voice model');
      if (params.voice !== undefined && !VOICES.includes(params.voice)) throw new Error('Unknown GPT-Live voice.');

      const deadline = AbortSignal.timeout(options.timeoutMs ?? 20_000);
      const requestSignal = signal ? AbortSignal.any([signal, deadline]) : deadline;
      const failure = (message: string) => new Error(signal?.aborted ? 'GPT-Live call was cancelled.'
        : deadline.aborted ? 'GPT-Live call timed out.' : message);

      let auth;
      try {
        requestSignal.throwIfAborted();
        auth = (await options.models.getAuth(PROVIDER, { signal: requestSignal }))?.auth;
        requestSignal.throwIfAborted();
      } catch { throw failure(SIGN_IN); }
      const token = auth?.apiKey?.trim();
      if (!auth || !token) throw failure(SIGN_IN);
      const accountId = getAccountId(token);
      if (!accountId) throw failure(SIGN_IN);

      let response: Response;
      try {
        const headers = new Headers();
        for (const [name, value] of Object.entries(auth.headers ?? {})) {
          if (value !== null) headers.set(name, value);
        }
        headers.set('authorization', `Bearer ${token}`);
        headers.set('chatgpt-account-id', accountId);
        headers.set('originator', 'felan');
        headers.set('openai-alpha', 'quicksilver=v2');
        headers.set('content-type', 'application/json');
        const baseUrl = (auth.baseUrl ?? BASE_URL).replace(/\/+$/u, '');
        response = await (options.fetch ?? globalThis.fetch)(`${baseUrl}/realtime/calls?intent=quicksilver&architecture=avas`, {
          method: 'POST', headers, redirect: 'manual', signal: requestSignal,
          body: JSON.stringify({ sdp: params.offer, session: {
            model: MODEL, instructions: params.instructions,
            ...(params.voice ? { audio: { output: { voice: params.voice } } } : {}),
            ...(params.initialItems?.length ? { initial_items: params.initialItems.map(item => ({
              type: 'message', role: item.role,
              content: [{ type: item.role === 'user' ? 'input_text' : 'output_text', text: item.text }],
            })) } : {}),
            delegation: { type: 'client', ack_filler: true },
          } }),
        });
      } catch { throw failure('GPT-Live call failed.'); }

      if (response.status !== 201 || requestSignal.aborted) {
        void response.body?.cancel().catch(() => {});
        const status = response.status;
        throw failure(status === 401 ? 'Your Codex login expired. Run /login.'
          : status === 403 ? 'GPT-Live access was denied (HTTP 403).'
          : status === 429 ? 'GPT-Live is rate limited. Try again shortly.'
          : `GPT-Live call failed (HTTP ${status}).`);
      }

      let answer: string | undefined;
      try { answer = await readAnswer(response, requestSignal); }
      catch { throw failure(INVALID_ANSWER); }
      if (requestSignal.aborted || !answer?.startsWith('v=0') || answer.includes(token)) throw failure(INVALID_ANSWER);
      return { answer };
    },
    async route(params, signal) {
      if (params.provider !== PROVIDER) throw new Error('Unknown voice provider');

      const deadline = AbortSignal.timeout(45_000);
      const requestSignal = signal ? AbortSignal.any([signal, deadline]) : deadline;
      let available;
      try {
        requestSignal.throwIfAborted();
        available = (await options.models.getAvailable(PROVIDER, { signal: requestSignal })).filter(model => model.provider === PROVIDER);
        requestSignal.throwIfAborted();
      } catch { throw new Error(requestSignal.aborted ? ROUTER_FAILED : 'Could not check the Codex models for the voice router.'); }
      const model = ROUTER_PREFERENCES.map(id => available.find(model => model.id === id)).find(Boolean)
        ?? available.find(model => /^gpt-\d/u.test(model.id) && !/codex|mini|nano/u.test(model.id));
      if (!model) throw new Error('No Codex model is available for the voice router');

      try {
        const answer = await options.models.completeSimple(model, routerContext(params, model), { reasoning: 'low', signal: requestSignal, maxTokens: 1024 });
        requestSignal.throwIfAborted();
        if (answer.stopReason === 'error' || answer.stopReason === 'aborted') throw new Error(ROUTER_FAILED);
        return routerResult(answer);
      } catch { throw new Error(ROUTER_FAILED); }
    },
  };
}

function routerContext(params: HostVoiceRouteParams, model: { api: AssistantMessage['api']; id: string }): Context {
  const timestamp = Date.now();
  const messages: Context['messages'] = [];
  const calls = new Map<string, Extract<AssistantMessage['content'][number], { type: 'toolCall' }>>();
  const replayIds = new Set<string>();
  const assistantMessage = (): AssistantMessage => ({
    role: 'assistant', content: [], api: model.api, provider: PROVIDER, model: model.id, stopReason: 'stop', timestamp,
    usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
  });
  for (const item of params.input) {
    switch (item.type) {
      case 'message':
        if (item.role === 'user') messages.push({ role: 'user', content: item.text, timestamp });
        else {
          const assistant = assistantMessage();
          if (item.text) assistant.content.push({ type: 'text', text: item.text });
          messages.push(assistant);
        }
        break;
      case 'function_call': {
        if (calls.has(item.callId)) throw new Error(ROUTER_FAILED);
        let assistant = messages.at(-1);
        if (assistant?.role !== 'assistant') {
          assistant = assistantMessage();
          messages.push(assistant);
        }
        // Pi's `call_id|item_id` suffix can refer to provider reasoning items absent from this replay.
        let id = item.callId.split('|', 1)[0]!;
        for (let salt = 0; !/^[A-Za-z0-9_-]{1,64}$/u.test(id) || replayIds.has(id); salt++) {
          id = `call_${createHash('sha256').update(`${salt}:${item.callId}`).digest('hex').slice(0, 48)}`;
        }
        replayIds.add(id);
        const call = { type: 'toolCall' as const, id, name: item.name, arguments: routerArguments(item.arguments) };
        assistant.content.push(call);
        assistant.stopReason = 'toolUse';
        calls.set(item.callId, call);
        break;
      }
      case 'function_call_output': {
        const call = calls.get(item.callId);
        if (!call) throw new Error(ROUTER_FAILED);
        calls.delete(item.callId);
        messages.push({ role: 'toolResult', toolCallId: call.id, toolName: call.name,
          content: [{ type: 'text', text: item.output }], isError: false, timestamp });
        break;
      }
    }
  }
  return { systemPrompt: params.instructions, tools: params.tools.map(({ name, description, parameters }) => ({ name, description, parameters })), messages };
}

function routerArguments(text: string): Record<string, JsonValue> {
  try {
    const args: unknown = JSON.parse(text);
    if (record(args)) {
      assertJson(args);
      return args;
    }
  } catch { /* Invalid arguments are replayed as an empty object. */ }
  return {};
}

function routerResult(answer: AssistantMessage): HostVoiceRouteResult {
  const text = answer.content.flatMap(part => part.type === 'text' ? [part.text] : []).join('');
  const output: HostVoiceRouteResult['output'] = text ? [{ type: 'message', text }] : [];
  for (const part of answer.content) {
    if (output.length === 16) break;
    if (part.type === 'toolCall') output.push({ type: 'function_call', callId: part.id, name: part.name, arguments: JSON.stringify(part.arguments) });
  }
  if (!output.length) throw new Error(ROUTER_FAILED);
  return parseSchema(HostVoiceRouteResultSchema, { output });
}

async function readAnswer(response: Response, signal: AbortSignal): Promise<string | undefined> {
  if (!response.body) return undefined;
  if (Number(response.headers.get('content-length')) > MAX_SDP_BYTES) {
    void response.body.cancel().catch(() => {});
    return undefined;
  }
  const reader = response.body.getReader();
  const cancel = () => { void reader.cancel().catch(() => {}); };
  signal.addEventListener('abort', cancel, { once: true });
  const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
  let bytes = 0;
  let answer = '';
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return answer + decoder.decode();
      bytes += value.byteLength;
      if (bytes > MAX_SDP_BYTES) return undefined;
      answer += decoder.decode(value, { stream: true });
    }
  } finally {
    signal.removeEventListener('abort', cancel);
    cancel();
    reader.releaseLock();
  }
}

function getAccountId(token: string): string | undefined {
  try {
    const parts = token.split('.');
    const payload = parts[1];
    if (parts.length !== 3 || !payload || !/^[A-Za-z0-9_-]+$/u.test(payload)) return undefined;
    const claims: unknown = JSON.parse(Buffer.from(payload, 'base64url').toString('utf8'));
    const auth = record(claims) ? claims['https://api.openai.com/auth'] : undefined;
    const id = record(auth) ? auth.chatgpt_account_id : undefined;
    return typeof id === 'string' && id.trim() ? id : undefined;
  } catch { return undefined; }
}

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}
