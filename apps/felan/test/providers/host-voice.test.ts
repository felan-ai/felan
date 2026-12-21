import { readFile } from 'node:fs/promises';
import { HostVoiceConnectParamsSchema, parseOperationResult, parseSchema, type HostVoiceConnectParams, type HostVoiceRouteParams } from '@felan-ai/session-protocol';
import { expect, it, vi } from 'vitest';
import { createHostVoice } from '../../src/providers/host-voice.js';
import { providerSession } from '../../../voice/src/engine/provider-session.js';

const PROVIDER = 'openai-codex';
const MODEL = 'gpt-live-1.1-codex';
const ACCOUNT_ID = 'fake-private-account-id';
const TOKEN = `header.${Buffer.from(JSON.stringify({ 'https://api.openai.com/auth': { chatgpt_account_id: ACCOUNT_ID } })).toString('base64url')}.signature`;
const SECRET_DETAILS = `${TOKEN} ${ACCOUNT_ID} synthetic-private-header`;
const SIGN_IN = 'Sign in to OpenAI Codex with /login to use GPT-Live.';
const INVALID_ANSWER = 'GPT-Live returned an invalid answer';
const ROUTER_FAILED = 'The voice router could not answer.';
const ANSWER = 'v=0\r\ns=Codex voice answer\r\n';
const params: HostVoiceConnectParams = {
  provider: PROVIDER, model: MODEL, offer: 'v=0\r\ns=voice offer\r\n', session: providerSession({ instructions: 'Speak clearly.' }),
};
const routeParams: HostVoiceRouteParams = {
  provider: PROVIDER, instructions: 'Find the right session.', tools: [
    { type: 'function', name: 'list_sessions', description: 'List sessions.', parameters: { type: 'object', additionalProperties: false } },
  ], input: [{ type: 'message', role: 'user', text: 'Which sessions are active?' }],
};

type Runtime = Parameters<typeof createHostVoice>[0]['models'];
type Model = Awaited<ReturnType<Runtime['getAvailable']>>[number];
type Answer = Awaited<ReturnType<Runtime['completeSimple']>>;
const API = 'openai-codex-responses';
const model = (id: string, provider = PROVIDER) => ({ id, provider, api: API }) as Model;
const answer: Answer = {
  role: 'assistant', api: API, provider: PROVIDER, model: 'gpt-6.1-sol', stopReason: 'stop', timestamp: 0,
  content: [{ type: 'text', text: 'A project is active.' }],
  usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
};

function fixture(options: { timeoutMs?: number } = {}) {
  const models = {
    isUsingSubscription: vi.fn(() => true),
    getAuth: vi.fn<Runtime['getAuth']>().mockResolvedValue({ auth: { apiKey: TOKEN }, source: 'OAuth' }),
    getAvailable: vi.fn<Runtime['getAvailable']>().mockResolvedValue([model('gpt-6.1-sol')]),
    completeSimple: vi.fn<Runtime['completeSimple']>().mockResolvedValue(answer),
  };
  const fetch = vi.fn<typeof globalThis.fetch>().mockImplementation(async () => new Response(ANSWER, { status: 201 }));
  return { models, fetch, host: createHostVoice({ ...options, models, fetch }) };
}

async function expectSafeError(result: Promise<unknown>, message: string): Promise<void> {
  await expect(result).rejects.toMatchObject({ message });
  await expect(result).rejects.not.toThrow(TOKEN);
  await expect(result).rejects.not.toThrow(ACCOUNT_ID);
  await expect(result).rejects.not.toThrow('synthetic-private-header');
}

it('matches the captured Codex connect request bytes', async () => {
  const { host, fetch } = fixture();
  await host.connect(parseSchema(HostVoiceConnectParamsSchema, { ...params, session: providerSession({ instructions: 'Speak clearly.', voice: 'cove', initialItems: [
    { role: 'user', text: 'Which session is active?' },
    { role: 'assistant', text: 'The project session is active.' },
  ] }) }));
  const captured = await readFile(new URL('../../../voice/test/fixtures/codex-connect-request.json', import.meta.url), 'utf8');
  expect(fetch.mock.calls[0]?.[1]?.body).toBe(captured.trimEnd());
});

it('advertises GPT-Live and its Codex v3 voices, with a login hint when signed out', async () => {
  const { host, models, fetch } = fixture();
  models.isUsingSubscription.mockReturnValueOnce(false);
  const signedOut = await host.models();
  expect(parseOperationResult('host.voice.models', signedOut)).toEqual({ models: [{
    provider: PROVIDER, id: MODEL, label: 'GPT-Live', login: 'Codex · ChatGPT login', billing: 'plan',
    available: false, reason: SIGN_IN, defaultVoice: 'cove',
    voices: ['juniper', 'maple', 'spruce', 'ember', 'vale', 'breeze', 'arbor', 'sol', 'cove', 'marin', 'aube', 'bubbie',
      'haetsal', 'hanul', 'himari', 'leher', 'miko', 'neer', 'porto', 'rindo', 'rio', 'rivage', 'selva', 'sonna', 'tinta', 'viola'],
  }] });
  const signedIn = await host.models();
  expect(signedIn.models[0]?.available).toBe(true);
  expect(signedIn.models[0]).not.toHaveProperty('reason');
  expect(models.isUsingSubscription).toHaveBeenCalledWith(PROVIDER);
  expect(models.getAuth).not.toHaveBeenCalled();
  expect(fetch).not.toHaveBeenCalled();
});

it('posts a Codex WebRTC offer with client delegation without looking up a router model', async () => {
  const { host, models, fetch } = fixture();
  models.getAuth.mockResolvedValue({ source: 'OAuth', auth: { apiKey: TOKEN, baseUrl: 'https://codex.example.test/backend///', headers: {
    'x-provider': 'forwarded', 'x-unused': null, Authorization: 'stale', originator: 'stale',
    'OpenAI-Alpha': 'stale', 'ChatGPT-Account-Id': 'stale', 'content-type': 'text/plain',
  } } });
  const session = providerSession({ instructions: 'Speak clearly.', voice: 'cove' });
  const result = await host.connect({ ...params, session });
  expect(parseOperationResult('host.voice.connect', result)).toEqual({ answer: ANSWER });
  expect(fetch).toHaveBeenCalledTimes(1);
  const [url, init] = fetch.mock.calls[0]!;
  expect(url).toBe('https://codex.example.test/backend/realtime/calls?intent=quicksilver&architecture=avas');
  expect(init).toMatchObject({ method: 'POST', redirect: 'manual', signal: expect.any(AbortSignal) });
  expect(models.getAuth).toHaveBeenCalledWith(PROVIDER, { signal: init?.signal });
  expect(models.getAvailable).not.toHaveBeenCalled();
  expect(models.completeSimple).not.toHaveBeenCalled();
  expect(Object.fromEntries(new Headers(init?.headers))).toEqual({ authorization: `Bearer ${TOKEN}`,
    'chatgpt-account-id': ACCOUNT_ID, originator: 'felan', 'openai-alpha': 'quicksilver=v2',
    'content-type': 'application/json', 'x-provider': 'forwarded',
  });
  expect(JSON.parse(String(init?.body))).toEqual({ sdp: params.offer, session: { ...session, model: MODEL } });
});

it('uses the default Codex endpoint and omits the audio override without a voice', async () => {
  const { host, fetch } = fixture();
  await host.connect(params);
  expect(fetch.mock.calls[0]?.[0]).toBe('https://chatgpt.com/backend-api/codex/realtime/calls?intent=quicksilver&architecture=avas');
  expect(JSON.parse(String(fetch.mock.calls[0]?.[1]?.body)).session).not.toHaveProperty('audio');
});

it('forwards the session JSON without interpreting provider fields', async () => {
  const { host, fetch } = fixture();
  const session = { custom: { future: [true, null, 2] }, audio: { output: { voice: 'future-voice' } } };
  await host.connect({ ...params, session });
  expect(JSON.parse(String(fetch.mock.calls[0]?.[1]?.body))).toEqual({ sdp: params.offer, session: { ...session, model: MODEL } });
  expect(session).not.toHaveProperty('model');
});

it('enforces the encoded session limit at the protocol boundary before calling the broker', async () => {
  const { host, fetch } = fixture();
  const overhead = Buffer.byteLength(JSON.stringify({ value: '' }));
  const value = 'é'.repeat((65_536 - overhead) / 2);
  const input = { ...params, session: { value } };
  expect(Buffer.byteLength(JSON.stringify(input.session))).toBe(65_536);
  await host.connect(parseSchema(HostVoiceConnectParamsSchema, input));
  expect(fetch).toHaveBeenCalledOnce();
  expect(() => parseSchema(HostVoiceConnectParamsSchema, { ...params, session: { value: `${value}x` } })).toThrow('Encoded field limit exceeded');
  expect(fetch).toHaveBeenCalledOnce();
});

it('completes one router step with grouped history, paired tool results, and JSON tools', async () => {
  const { host, models, fetch } = fixture();
  const preferred = model('gpt-6.1-sol');
  models.getAvailable.mockResolvedValue([model('gpt-6-sol'), model('gpt-6.2-sol'), preferred]);
  models.completeSimple.mockResolvedValueOnce({ ...answer, stopReason: 'toolUse', content: [
    { type: 'thinking', thinking: SECRET_DETAILS }, { type: 'text', text: 'Found ' }, { type: 'text', text: 'it.' },
    { type: 'toolCall', id: 'call_focus|fc_focus', name: 'focus_session', arguments: { id: 'work' } },
  ] });
  const result = await host.route({ ...routeParams, input: [
    ...routeParams.input, { type: 'message', role: 'assistant', text: 'Checking.' },
    { type: 'function_call', callId: 'call_list|fc_list', name: 'list_sessions', arguments: '{"limit":2}' },
    { type: 'function_call', callId: 'call_other', name: 'list_sessions', arguments: '{invalid' },
    { type: 'function_call_output', callId: 'call_list|fc_list', output: 'Project work' },
    { type: 'function_call_output', callId: 'call_other', output: 'No other results' },
    { type: 'message', role: 'assistant', text: 'There is a project.' },
    { type: 'message', role: 'user', text: 'Open it.' },
  ] });
  expect(parseOperationResult('host.voice.route', result)).toEqual({ output: [
    { type: 'message', text: 'Found it.' },
    { type: 'function_call', callId: 'call_focus|fc_focus', name: 'focus_session', arguments: '{"id":"work"}' },
  ] });
  expect(models.completeSimple).toHaveBeenCalledExactlyOnceWith(preferred, {
    systemPrompt: routeParams.instructions, tools: routeParams.tools.map(({ type: _, ...tool }) => tool),
    messages: [
      { role: 'user', content: 'Which sessions are active?', timestamp: expect.any(Number) },
      { ...answer, timestamp: expect.any(Number), stopReason: 'toolUse', content: [{ type: 'text', text: 'Checking.' },
        { type: 'toolCall', id: 'call_list', name: 'list_sessions', arguments: { limit: 2 } },
        { type: 'toolCall', id: 'call_other', name: 'list_sessions', arguments: {} }] },
      { role: 'toolResult', toolCallId: 'call_list', toolName: 'list_sessions', content: [{ type: 'text', text: 'Project work' }], isError: false, timestamp: expect.any(Number) },
      { role: 'toolResult', toolCallId: 'call_other', toolName: 'list_sessions', content: [{ type: 'text', text: 'No other results' }], isError: false, timestamp: expect.any(Number) },
      { ...answer, timestamp: expect.any(Number), content: [{ type: 'text', text: 'There is a project.' }] },
      { role: 'user', content: 'Open it.', timestamp: expect.any(Number) },
    ],
  }, { reasoning: 'low', signal: expect.any(AbortSignal), maxTokens: 1024 });
  expect(models.getAvailable).toHaveBeenCalledExactlyOnceWith(PROVIDER, { signal: models.completeSimple.mock.calls[0]?.[2]?.signal });
  expect(models.getAuth).not.toHaveBeenCalled();
  expect(fetch).not.toHaveBeenCalled();
});

it('builds a tool-only turn with Responses-compatible pairing for non-native call IDs', async () => {
  const { host, models } = fixture();
  const callId = 'extérieur'.repeat(12);
  await host.route({ ...routeParams, input: [
    { type: 'function_call', callId, name: 'list_sessions', arguments: '[]' },
    { type: 'function_call_output', callId, output: 'Done' },
  ] });
  const messages = models.completeSimple.mock.calls[0]?.[1].messages;
  expect(messages).toEqual([
    { ...answer, timestamp: expect.any(Number), stopReason: 'toolUse', content: [
      { type: 'toolCall', id: expect.stringMatching(/^[A-Za-z0-9_-]{1,64}$/u), name: 'list_sessions', arguments: {} },
    ] },
    { role: 'toolResult', toolCallId: expect.any(String), toolName: 'list_sessions', content: [{ type: 'text', text: 'Done' }],
      isError: false, timestamp: expect.any(Number) },
  ]);
  const [assistant, toolResult] = messages ?? [];
  const call = assistant?.role === 'assistant' ? assistant.content[0] : undefined;
  expect(toolResult?.role === 'toolResult' && toolResult.toolCallId).toBe(call?.type === 'toolCall' && call.id);
});

it('caps tool-only output at 16 items without adding empty text', async () => {
  const { host, models } = fixture();
  const calls = Array.from({ length: 17 }, (_, index) => ({ type: 'toolCall' as const, id: `call_${index}`, name: 'list_sessions', arguments: { index } }));
  models.completeSimple.mockResolvedValueOnce({ ...answer, content: [{ type: 'text', text: '' }, ...calls] });
  await expect(host.route(routeParams)).resolves.toEqual({ output: calls.slice(0, 16).map(call => ({
    type: 'function_call', callId: call.id, name: call.name, arguments: JSON.stringify(call.arguments),
  })) });
});

it.each([
  { catalog: [model('gpt-6-sol'), model('gpt-6.2-sol')], router: 'gpt-6.2-sol' },
  { catalog: [model('gpt-5.6-sol'), model('gpt-6-sol')], router: 'gpt-6-sol' },
  { catalog: [model('gpt-6.1-sol', 'openai'), model('gpt-5-mini'), model('gpt-5-nano'), model('gpt-5-codex'), model('other'),
    model('gpt-5.6-luna'), model('gpt-6.3-astra')], router: 'gpt-5.6-luna' },
])('uses $router when more-preferred Codex routers are absent', async ({ catalog, router }) => {
  const { host, models } = fixture();
  models.getAvailable.mockResolvedValue(catalog);
  await host.route(routeParams);
  expect(models.completeSimple.mock.calls[0]?.[0]).toBe(catalog.find(item => item.id === router));
});

it('rejects unknown providers and models before resolving credentials', async () => {
  const { host, models, fetch } = fixture();
  await expectSafeError(host.connect({ ...params, provider: 'openai' }), 'Unknown voice model');
  await expectSafeError(host.connect({ ...params, model: 'gpt-live-1.1' }), 'Unknown voice model');
  expect(fetch).not.toHaveBeenCalled();
  expect(models.getAuth).not.toHaveBeenCalled();
});

it.each([MODEL, 'different-model', '', null])('rejects a top-level session model %j before resolving credentials', async model => {
  const { host, models, fetch } = fixture();
  await expectSafeError(host.connect({ ...params, session: { model } }), 'Voice session must not set model; use the connect model field.');
  expect(fetch).not.toHaveBeenCalled();
  expect(models.getAuth).not.toHaveBeenCalled();
});

it('gives a login hint for missing, invalid or unresolvable Codex credentials', async () => {
  const { host, models, fetch } = fixture();
  models.getAuth.mockResolvedValueOnce(undefined)
    .mockResolvedValueOnce({ auth: { apiKey: `header.${ACCOUNT_ID}.signature` }, source: 'OAuth' })
    .mockRejectedValueOnce(new Error(SECRET_DETAILS));
  for (let attempt = 0; attempt < 3; attempt++) await expectSafeError(host.connect(params), SIGN_IN);
  expect(models.getAvailable).not.toHaveBeenCalled();
  expect(fetch).not.toHaveBeenCalled();
});

it('rejects unknown router providers before looking up models', async () => {
  const { host, models } = fixture();
  await expectSafeError(host.route({ ...routeParams, provider: 'openai' }), 'Unknown voice provider');
  expect(models.getAvailable).not.toHaveBeenCalled();
  expect(models.completeSimple).not.toHaveBeenCalled();
});

it('rejects a catalog with no eligible Codex router and hides catalog errors', async () => {
  const { host, models } = fixture();
  models.getAvailable.mockResolvedValueOnce([model('gpt-6.1-sol', 'openai'), model('gpt-5-mini')])
    .mockRejectedValueOnce(new Error(SECRET_DETAILS));
  await expectSafeError(host.route(routeParams), 'No Codex model is available for the voice router');
  await expectSafeError(host.route(routeParams), 'Could not check the Codex models for the voice router.');
  expect(models.completeSimple).not.toHaveBeenCalled();
});

it('hides router failures, unsuccessful partial responses, and responses without usable output', async () => {
  const { host, models } = fixture();
  models.completeSimple.mockRejectedValueOnce(new Error(SECRET_DETAILS))
    .mockResolvedValueOnce({ ...answer, stopReason: 'error', errorMessage: SECRET_DETAILS })
    .mockResolvedValueOnce({ ...answer, stopReason: 'aborted', errorMessage: SECRET_DETAILS })
    .mockResolvedValueOnce({ ...answer, content: [{ type: 'thinking', thinking: SECRET_DETAILS }] });
  for (let attempt = 0; attempt < 4; attempt++) await expectSafeError(host.route(routeParams), ROUTER_FAILED);
});

it('rejects a tool result with no preceding call without completing', async () => {
  const { host, models } = fixture();
  await expectSafeError(host.route({ ...routeParams, input: [
    { type: 'function_call_output', callId: 'call_missing', output: 'Unknown' },
  ] }), ROUTER_FAILED);
  expect(models.completeSimple).not.toHaveBeenCalled();
});

it('uses a 45-second deadline and aborts routing with the caller without leaking abort details', async () => {
  const timer = vi.spyOn(AbortSignal, 'timeout');
  try {
    for (const source of ['deadline', 'caller']) {
      const { host, models } = fixture();
      const deadline = new AbortController();
      const caller = new AbortController();
      timer.mockReturnValue(deadline.signal);
      const entered = Promise.withResolvers<void>();
      models.completeSimple.mockImplementationOnce(async (_model, _context, options) => {
        entered.resolve();
        await new Promise<void>(resolve => options?.signal?.addEventListener('abort', () => resolve(), { once: true }));
        throw new Error(SECRET_DETAILS);
      });
      const pending = host.route(routeParams, caller.signal);
      await entered.promise;
      (source === 'deadline' ? deadline : caller).abort(new Error(SECRET_DETAILS));
      await expectSafeError(pending, ROUTER_FAILED);
      expect(models.completeSimple.mock.calls[0]?.[2]?.signal?.aborted).toBe(true);
    }
    expect(timer.mock.calls).toEqual([[45_000], [45_000]]);
  } finally { timer.mockRestore(); }
});

it.each([
  { status: 200, message: 'GPT-Live call failed (HTTP 200).' },
  { status: 307, message: 'GPT-Live call failed (HTTP 307).' },
  { status: 401, message: 'Your Codex login expired. Run /login.' },
  { status: 403, message: 'GPT-Live access was denied (HTTP 403).' },
  { status: 429, message: 'GPT-Live is rate limited. Try again shortly.' },
  { status: 500, message: 'GPT-Live call failed (HTTP 500).' },
])('maps HTTP $status without exposing upstream details', async ({ status, message }) => {
  const { host, fetch } = fixture();
  fetch.mockResolvedValue(new Response(SECRET_DETAILS, { status, headers: { 'x-private': SECRET_DETAILS } }));
  await expectSafeError(host.connect(params), message);
});

it('hides transport errors and rejects malformed answers or answers that echo the token', async () => {
  const { host, fetch } = fixture();
  fetch.mockRejectedValueOnce(new Error(SECRET_DETAILS));
  await expectSafeError(host.connect(params), 'GPT-Live call failed.');
  fetch.mockResolvedValueOnce(new Response(SECRET_DETAILS, { status: 201 }))
    .mockResolvedValueOnce(new Response(`${ANSWER}${TOKEN}`, { status: 201 }));
  await expectSafeError(host.connect(params), INVALID_ANSWER);
  await expectSafeError(host.connect(params), INVALID_ANSWER);
});

it('limits the answer to 64 KiB of actual UTF-8 bytes and cancels oversized streams', async () => {
  const { host, fetch } = fixture();
  const maxBytes = 64 * 1024;
  const exact = `v=0\n${'é'.repeat((maxBytes - 4) / 2)}`;
  fetch.mockResolvedValueOnce(new Response(exact, { status: 201 }));
  expect(await host.connect(params)).toEqual({ answer: exact });

  const cancel = vi.fn();
  const queue = [new TextEncoder().encode(exact), new Uint8Array([0x61])];
  fetch.mockResolvedValueOnce(new Response(new ReadableStream<Uint8Array>({
    pull(controller) { const next = queue.shift(); if (next) controller.enqueue(next); }, cancel,
  }), { status: 201, headers: { 'content-length': '8' } }));
  await expectSafeError(host.connect(params), INVALID_ANSWER);
  expect(cancel).toHaveBeenCalledOnce();
});

it('rejects a declared oversized answer without reading the stream', async () => {
  const { host, fetch } = fixture();
  const pull = vi.fn();
  const cancel = vi.fn();
  fetch.mockResolvedValueOnce(new Response(new ReadableStream({ pull, cancel }, { highWaterMark: 0 }), {
    status: 201, headers: { 'content-length': String(64 * 1024 + 1) },
  }));
  await expectSafeError(host.connect(params), INVALID_ANSWER);
  expect(pull).not.toHaveBeenCalled();
  expect(cancel).toHaveBeenCalledOnce();
});

it('combines its deadline with the caller signal and does not expose abort reasons', async () => {
  const { host, fetch } = fixture({ timeoutMs: 20 });
  fetch.mockImplementation(async (_url, init) => new Promise<Response>((_resolve, reject) => {
    if (init?.signal?.aborted) reject(new Error(SECRET_DETAILS));
    else init?.signal?.addEventListener('abort', () => reject(new Error(SECRET_DETAILS)), { once: true });
  }));
  const caller = new AbortController();
  await expectSafeError(host.connect(params, caller.signal), 'GPT-Live call timed out.');
  expect(caller.signal.aborted).toBe(false);

  const late = fixture();
  const reading = Promise.withResolvers<void>();
  const cancel = vi.fn();
  late.fetch.mockResolvedValue(new Response(new ReadableStream({ pull: () => reading.resolve(), cancel }, { highWaterMark: 0 }), { status: 201 }));
  const result = late.host.connect(params, caller.signal);
  await reading.promise;
  caller.abort(new Error(SECRET_DETAILS));
  await expectSafeError(result, 'GPT-Live call was cancelled.');
  expect(cancel).toHaveBeenCalledOnce();
});
