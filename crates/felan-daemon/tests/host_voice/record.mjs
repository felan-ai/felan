import { writeFile } from 'node:fs/promises';
import { createHostVoice } from '../../../../original/apps/felan/dist/providers/host-voice.js';

if (process.versions.node !== '22.23.4') throw new Error('Use Node 22.23.4');
const provider = 'openai-codex';
const model = 'gpt-live-1.1-codex';
const token = `header.${Buffer.from(JSON.stringify({ 'https://api.openai.com/auth': { chatgpt_account_id: 'synthetic-account' } })).toString('base64url')}.signature`;
const connect = { provider, model, offer: 'v=0\r\ns=offer\r\n', instructions: 'Speak clearly.' };
const route = { provider, instructions: 'Find the session.', tools: [{ type: 'function', name: 'list_sessions', description: 'List sessions.', parameters: { type: 'object', additionalProperties: false } }], input: [{ type: 'message', role: 'user', text: 'Which session?' }] };
const modelSpec = (id, p = provider) => ({ id, provider: p, api: 'openai-codex-responses' });
const answer = { role: 'assistant', api: 'openai-codex-responses', provider, model: 'gpt-6.1-sol', stopReason: 'stop', timestamp: 0, content: [{ type: 'text', text: 'A project is active.' }], usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } } };
const call = (callId, args = '{}') => ({ type: 'function_call', callId, name: 'list_sessions', arguments: args });
const result = callId => ({ type: 'function_call_output', callId, output: 'Done' });
const cases = [
  { name: 'signed-in', op: 'models' }, { name: 'signed-out', op: 'models', subscription: false },
  { name: 'availability-cancelled', op: 'models', cancel: true },
  { name: 'connect-default', op: 'connect' },
  { name: 'connect-voice-history', op: 'connect', params: { ...connect, voice: 'cove', initialItems: [{ role: 'user', text: 'First' }, { role: 'assistant', text: 'Second' }] }, headers: { 'x-provider': 'forwarded', Authorization: 'stale', originator: 'stale', 'OpenAI-Alpha': 'stale', 'ChatGPT-Account-Id': 'stale', 'content-type': 'text/plain' } },
  { name: 'connect-empty-history', op: 'connect', params: { ...connect, initialItems: [] } },
  { name: 'unknown-provider', op: 'connect', params: { ...connect, provider: 'openai' } },
  { name: 'unknown-model', op: 'connect', params: { ...connect, model: 'other' } },
  { name: 'unknown-voice', op: 'connect', params: { ...connect, voice: 'alloy' } },
  ...['missing', 'invalid', 'error', 'blank-account', 'extra-parts'].map(auth => ({ name: `auth-${auth}`, op: 'connect', auth })),
  { name: 'connect-cancelled', op: 'connect', cancel: true },
  { name: 'connect-transport-error', op: 'connect', transportError: true },
  { name: 'connect-body-cancelled', op: 'connect', cancelDuringBody: true },
  { name: 'connect-auth-timeout', op: 'connect', authTimeout: true },
  ...[200, 307, 401, 403, 429, 500].map(status => ({ name: `http-${status}`, op: 'connect', status })),
  ...['bad', 'token', 'invalid-utf8', 'bom', 'exact', 'oversized', 'declared-oversized'].map(body => ({ name: `answer-${body}`, op: 'connect', body })),
  { name: 'route-message', op: 'route' },
  { name: 'route-provider', op: 'route', params: { ...route, provider: 'openai' } },
  { name: 'route-cancelled', op: 'route', cancel: true },
  { name: 'route-completion-cancelled', op: 'route', cancelDuringCompletion: true },
  { name: 'route-catalog-error', op: 'route', catalogError: true },
  { name: 'route-no-model', op: 'route', catalog: [modelSpec('gpt-5-mini'), modelSpec('gpt-6.1-sol', 'openai')] },
  ...[['gpt-6-sol', 'gpt-6.2-sol', 'gpt-6.1-sol'], ['gpt-6-sol', 'gpt-6.2-sol'], ['gpt-5.6-sol', 'gpt-6-sol'], ['gpt-5-mini', 'gpt-5-nano', 'gpt-5-codex', 'other', 'gpt-5.6-luna', 'gpt-6.3-astra']].map((ids, i) => ({ name: `route-choice-${i}`, op: 'route', catalog: ids.map(id => modelSpec(id)) })),
  { name: 'route-replay', op: 'route', params: { ...route, input: [...route.input, { type: 'message', role: 'assistant', text: 'Checking.' }, call('call_list|fc_list', '{"limit":2}'), call('call_other', 'bad'), result('call_list|fc_list'), result('call_other')] }, reply: { ...answer, stopReason: 'toolUse', content: [{ type: 'thinking', thinking: 'hidden' }, { type: 'text', text: 'Found ' }, { type: 'text', text: 'it.' }, { type: 'toolCall', id: 'call_focus|fc_focus', name: 'focus_session', arguments: { id: 'work' } }] } },
  { name: 'route-replay-ids', op: 'route', params: { ...route, input: [call('extérieur'.repeat(12), '[]'), result('extérieur'.repeat(12)), call('same|one'), result('same|one'), call('same|two'), result('same|two')] } },
  { name: 'route-orphan', op: 'route', params: { ...route, input: [result('missing')] } },
  { name: 'route-duplicate', op: 'route', params: { ...route, input: [call('duplicate'), call('duplicate')] } },
  { name: 'route-error', op: 'route', completionError: true },
  ...['error', 'aborted'].map(stopReason => ({ name: `route-${stopReason}-answer`, op: 'route', reply: { ...answer, stopReason } })),
  { name: 'route-empty', op: 'route', reply: { ...answer, content: [{ type: 'thinking', thinking: 'hidden' }] } },
  { name: 'route-cap', op: 'route', reply: { ...answer, content: Array.from({ length: 17 }, (_, i) => ({ type: 'toolCall', id: `call_${i}`, name: 'list_sessions', arguments: { index: i } })) } },
  { name: 'route-invalid-output', op: 'route', reply: { ...answer, content: [{ type: 'toolCall', id: '', name: 'bad name', arguments: {} }] } },
];
const bodyBytes = spec => {
  switch (spec) {
    case 'bad': return Buffer.from('not SDP'); case 'token': return Buffer.from(`v=0\n${token}`);
    case 'invalid-utf8': return Buffer.from([118, 61, 48, 10, 255]); case 'bom': return Buffer.from('\uFEFFv=0\n');
    case 'exact': return Buffer.from(`v=0\n${'é'.repeat((65536 - 4) / 2)}`);
    case 'oversized': return Buffer.from(`v=0\n${'a'.repeat(65533)}`);
    default: return Buffer.from('v=0\r\ns=answer\r\n');
  }
};
for (const c of cases) {
  c.params ??= c.op === 'connect' ? connect : c.op === 'route' ? route : null;
  c.catalog ??= [modelSpec('gpt-6.1-sol')]; c.reply ??= answer;
  const observed = {};
  const models = {
    isUsingSubscription: () => c.subscription !== false,
    getAuth: async (_provider, options) => {
      if (c.authTimeout) return new Promise((_resolve, reject) => options.signal.addEventListener('abort', () => reject(new Error('synthetic secret')), { once: true }));
      if (c.auth === 'error') throw new Error('synthetic secret');
      if (c.auth === 'missing') return undefined;
      const apiKey = c.auth === 'invalid' ? 'header.invalid.signature' : c.auth === 'blank-account' ? `header.${Buffer.from(JSON.stringify({ 'https://api.openai.com/auth': { chatgpt_account_id: ' ' } })).toString('base64url')}.sig` : c.auth === 'extra-parts' ? `${token}.extra` : token;
      return { source: 'OAuth', auth: { apiKey, headers: c.headers ?? {}, baseUrl: 'http://127.0.0.1:1/backend///' } };
    },
    getAvailable: async () => { if (c.catalogError) throw new Error('synthetic secret'); return c.catalog; },
    completeSimple: async (model, context, options) => {
      observed.completion = { model, context: { ...context, messages: context.messages.map(m => ({ ...m, timestamp: 0 })) }, options: { reasoning: options.reasoning, maxTokens: options.maxTokens } };
      if (c.cancelDuringCompletion) { controller.abort(); throw new Error('synthetic secret'); }
      if (c.completionError) throw new Error('synthetic secret'); return c.reply;
    },
  };
  const host = createHostVoice({ models, timeoutMs: c.authTimeout ? 10 : undefined, fetch: async (url, init) => {
    observed.request = { path: new URL(url).pathname + new URL(url).search, method: init.method, headers: Object.fromEntries(new Headers(init.headers)), body: JSON.parse(init.body) };
    if (c.transportError) throw new Error('synthetic secret');
    if (c.cancelDuringBody) return new Response(new ReadableStream({ pull() { controller.abort(); } }), { status: 201 });
    const bytes = bodyBytes(c.body);
    return new Response(new ReadableStream({ start(controller) { controller.enqueue(bytes); controller.close(); } }), { status: c.status ?? 201, headers: c.body === 'declared-oversized' ? { 'content-length': '65537' } : {} });
  } });
  const controller = new AbortController(); if (c.cancel) controller.abort();
  const keepAlive = c.authTimeout ? setInterval(() => {}, 1000) : undefined;
  try { c.expected = { result: await (c.op === 'models' ? host.models(controller.signal) : host[c.op](c.params, controller.signal)) }; }
  catch (error) { c.expected = { error: error.message }; }
  finally { if (keepAlive) clearInterval(keepAlive); }
  c.observed = observed;
}
await writeFile(new URL('reference.json', import.meta.url), JSON.stringify({ token, cases }, null, 2) + '\n');
console.log(`Recorded ${cases.length} provider cases from the original on Node ${process.versions.node}.`);
