import assert from 'node:assert/strict';
import { once } from 'node:events';
import { access, readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';

const pi = new URL('../../../../packages/agent-core/node_modules/@earendil-works/pi-ai/dist/', import.meta.url);
const selection = new URL('../../../../apps/felan/dist/providers/classifier.js', import.meta.url);
const runtime = new URL('../../../../packages/agent-core/dist/classifier/pi-classifier.js', import.meta.url);
const load = (path) => import(new URL(path, pi));
try {
  for (const url of [new URL('api/typesafe-system-one.js', pi), new URL('api/llama-cpp-classify.js', pi), selection, runtime]) await access(url);
} catch {
  console.error('Skipping regeneration: Pi 1.7.0 or built Felan modules are missing. Rust replay uses the checked-in cases.');
  process.exit(0);
}
assert.match(process.version, /^v22\./);
const typesafe = (await load('api/typesafe-system-one.js')).classify;
const cloudflare = (await load('providers/cloudflare-workers-ai.js')).cloudflareWorkersAIProvider();
const copilot = (await load('providers/github-copilot.js')).githubCopilotProvider();
const llama = (await load('api/llama-cpp-classify.js')).classify;
const llamaOnly = process.argv.includes('--llama');
const decisions = (await load('api/openai-decisions.js')).classify;
const images = (await load('api/openrouter-images.js')).generateImages;
const { createPiClassifier } = await import(runtime);
const { selectLocalClassifierModel } = await import(selection);
const { createModels } = await load('models.js');
const providers = (await load('providers/all.js')).builtinProviders();
const { providers: catalog } = JSON.parse(await readFile(new URL('../../felan-catalog/data/catalog.json', import.meta.url), 'utf8'));
const classifierApis = ['typesafe-system-one', 'cloudflare-workers-ai-system-one', 'openai-decisions'];
const all = catalog.flatMap((p) => p.models).filter((m) =>
  m.type === 'classifier' && classifierApis.includes(m.api) || m.type === 'image' && m.api === 'openrouter-images');
const questions = {
  decision: { type: 'choice', instructions: 'Pick 🎯', criteria: { b: '', a: 'An example' } },
  '2': { type: 'bool', instructions: 'Test it', criteria: { true: 'Valid', false: 'Invalid' } },
  '1': { type: 'score', instructions: 'Grade it', criteria: ['bad', 'good'] },
};
const state = { z: '☃', 10: ['a', null], 2: { numeric: -0, exponent: 1e-7, ok: true } };
const picture = (mimeType) => ({ type: 'image', data: 'YWJjZA==', mimeType });
const png = picture('image/png');
const jpeg = picture('image/jpeg');
const webp = picture('image/webp');
const gif = picture('image/gif');
const text = { type: 'text', text: 'Draw a moon 🌒' };
const answerMap = {
  decision: { type: 'choice', choice: 'a', probabilities: { b: 0.125, a: 0.875 }, confidence: 0.875 },
  '1': { type: 'score', score: -0.5, confidence: 0.9 },
  '2': { type: 'noul', noul: 0.8 },
  extra: { type: 'score', score: 2 },
};
const decisionAnswers = [null, {}, ...Object.entries(answerMap).map(([name, a]) => ({ name, ...a,
  ...(a.probabilities ? { probabilities: Object.entries(a.probabilities).map(([value, probability]) => ({ value, probability })) } : {}),
  ...(a.type === 'noul' ? { type: 'predicate', probability: a.noul } : {}),
}))];
const systemUsage = { input_tokens: 100, output_tokens: 17, input_tokens_details: { cached_tokens: 7, cache_write_tokens: 15 } };
const systemResult = { id: 'classification', answers: answerMap, usage: systemUsage };
const decisionResult = { id: 'ignored-decisions-id', answers: decisionAnswers, usage: systemUsage };
const imageResult = {
  id: 'image-output',
  choices: [{ finish_reason: 'end', message: { content: 'image follows', images: [
    { image_url: 'data:image/png;base64,YQ==' }, { image_url: { url: 'data:image/webp;base64,Yg==' } },
    { image_url: 'https://invalid.example/path' }, { image_url: 'data:image/png;base64,' }, {},
    { image_url: 'data:image/png;base64,YQ==\n' }, { image_url: 'data:image/png;bad;base64,YQ==' },
  ] } }],
  usage: { prompt_tokens: 130, completion_tokens: 85, prompt_tokens_details: { cached_tokens: 15, cache_write_tokens: 4 },
    completion_tokens_details: { reasoning_tokens: 9, image_tokens: 22 }, cost: 0.04, is_byok: true,
    cost_details: { upstream_inference_cost: null, upstream_inference_prompt_cost: 0.05, upstream_inference_completions_cost: 0.08 } },
};
const response = (value, status = 200, headers = {}, mime = 'application/json') => ({ status, headers, mime, body: JSON.stringify(value) });
const routes = (m) => {
  const url = new URL(m.baseUrl);
  return 'http://127.0.0.1' + decodeURI(url.pathname.replace(/\/$/, ''));
};
const cases = [];
function add(name, model, patch = {}) {
  const image = model.type === 'image';
  const workers = model.api.startsWith('cloudflare');
  const cf = { success: true, result: model.id.startsWith('@cf/') ? systemResult : { state: 'Completed', result: systemResult } };
  const value = image ? imageResult : workers ? cf : model.api === 'openai-decisions' ? decisionResult : systemResult;
  const { options = {}, ...rest } = patch;
  cases.push({ name, model: { ...model, baseUrl: routes(model) },
    context: image ? { input: [text, png] } : { state, questions, ...(model.input.includes('image') ? { images: [png, jpeg] } : {}) },
    options: { apiKey: 'fixture-key', maxRetries: 0, ...(workers ? { env: { CLOUDFLARE_ACCOUNT_ID: 'fixture-account' } } : {}), ...options },
    responses: [response(value)], ...rest,
  });
}
for (const model of all) add(`catalog:${model.provider}/${model.id}:${model.type}`, model);
const ts = all.find((m) => m.provider === 'typesafe');
const or = all.find((m) => m.provider === 'openrouter' && m.type === 'classifier');
const cf = all.find((m) => m.id === '@cf/cloudflare/clef');
const jevCf = all.find((m) => m.id === 'typesafe/jev' && m.provider === cf.provider);
const ai = all.find((m) => m.provider === 'openai' && m.type === 'classifier');
const im = all.find((m) => m.type === 'image');
const clf = (imgs = [], qs = questions) => ({ state, questions: qs, images: imgs });
const withoutCompat = (m) => ({ ...m, compat: undefined });
const noRequest = { responses: [] };
add('typesafe-text-only', withoutCompat(ts), { context: clf() });
add('typesafe-detected-assets', withoutCompat(ts));
add('typesafe-images-header-false', { ...ts, compat: { sendImageOptInHeader: false } });
add('typesafe-images-header-override', ts, { options: { headers: { 'typesafe-danger-zone-images': 'false' } } });
add('typesafe-images-header-remove', ts, { options: { headers: { 'TypeSafe-Danger-Zone-Images': null } } });
add('typesafe-image-bad-mime', ts, { ...noRequest, context: clf([webp]) });
add('typesafe-no-image-support', { ...ts, input: ['text'] }, { ...noRequest, context: clf([png]) });
add('openrouter-state-image-urls-detected', withoutCompat(or), { context: clf([webp, gif]),
  responses: [response({ ...systemResult, usage: { ...systemUsage, cost: 0.2, is_byok: false } })] });
add('openrouter-proxy-image-urls-detected', { ...withoutCompat(or), provider: 'fixture-proxy' }, {
  baseUrlOverride: 'http://127.0.0.1/proxy/openrouter.ai/v1', context: clf([webp, gif]),
});
add('openrouter-attribution', or, { options: { identity: { userAgent: 'short', attribution: { name: 'Felan fixture', url: 'https://invalid.example', categories: ['cli-agent', 'qa'] } } } });
add('cloudflare-detected-clef', withoutCompat(cf), { context: clf([png, jpeg, webp, webp]) });
add('cloudflare-detected-jev', withoutCompat(jevCf));
add('cloudflare-gateway', cf, { model: { ...cf, baseUrl: 'http://127.0.0.1/gateway/{CLOUDFLARE_ACCOUNT_ID}/{CLOUDFLARE_GATEWAY_ID}///' },
  options: { env: { CLOUDFLARE_ACCOUNT_ID: 'fake', CLOUDFLARE_GATEWAY_ID: 'gateway-id' } } });
add('cloudflare-no-placeholders-values', cf, { options: { env: {} }, context: clf() });
add('cloudflare-over-image-limit', cf, { ...noRequest, context: clf(Array(5).fill(png)) });
add('cloudflare-bad-mime', cf, { ...noRequest, context: clf([gif]) });
for (const [name, value] of Object.entries({ errors: { success: false, errors: [{ message: 'one' }, {}, { message: 'two' }] },
  'empty-errors': { success: false, errors: [{}] }, pending: { result: { state: 'Running' } }, missing: { result: {} },
  'invalid-result': { result: { state: 'Completed', result: [] } }, 'no-result': { success: true } })) {
  add(`cloudflare-${name}`, cf, { responses: [response(value)] });
}
add('decisions-bare-state', ai, { options: { temperature: 0.4 }, context: clf([], { ...questions, '2': { ...questions['2'], criteria: { true: '', false: 'Only false' } } }) });
add('decisions-empty-predicate-meanings', ai, { context: clf([], { ...questions, '2': { ...questions['2'], criteria: { true: '', false: '' } } }) });
add('decisions-image-limit', ai, { context: clf(Array(128).fill(webp)) });
add('decisions-over-image-limit', ai, { ...noRequest, context: clf(Array(129).fill(png)) });
add('decisions-last-duplicate-wins', ai, { responses: [response({ ...decisionResult, answers: [
  ...decisionAnswers, { ...decisionAnswers.find((a) => a?.name === '2'), probability: 0.123 },
] })] });
add('decisions-malformed-probability-entry', ai, { responses: [response({ ...decisionResult, answers: [
  ...decisionAnswers, { ...answerMap.decision, name: 'decision', probabilities: [{ probability: 0.5 }] },
] })] });
add('decisions-refused', ai, { responses: [response({ ...decisionResult, answers: [{ name: '1', type: 'refusal' }] })] });
add('decisions-not-array', ai, { responses: [response({ answers: {} })] });
add('decisions-504-no-retry', ai, { options: { maxRetries: 2 }, responses: [response('gateway timeout', 504)] });
for (const [label, model] of [['system', ts], ['decisions', ai]]) {
  const system = model === ts;
  const base = system ? systemResult : decisionResult;
  const wrongAnswer = (key, value) => ({ ...base, answers: system ? { ...answerMap, [key]: value }
    : [...decisionAnswers, { name: key, ...value }] });
  for (const [name, data] of Object.entries({
    'missing-answer': { ...base, answers: system ? {} : [] }, 'wrong-bool-type': wrongAnswer('2', { type: 'score' }),
    'bad-bool-number': wrongAnswer('2', { type: system ? 'noul' : 'predicate', noul: 'x', probability: 'x' }),
    'wrong-score-type': wrongAnswer('1', { type: 'bool' }), 'bad-score-number': wrongAnswer('1', { type: 'score', score: false }),
    'bad-score-confidence': wrongAnswer('1', { type: 'score', score: 1, confidence: null }),
    'wrong-choice': wrongAnswer('decision', { type: 'choice', choice: false }),
    'bad-probabilities': wrongAnswer('decision', { type: 'choice', choice: 'a', probabilities: null }),
    'bad-probability-entry': wrongAnswer('decision', { type: 'choice', choice: 'a', probabilities: system ? { a: null } : [{ value: 'a', probability: null }] }),
    'bad-choice-confidence': wrongAnswer('decision', { type: 'choice', choice: 'a', probabilities: system ? {} : [], confidence: false }),
    'no-usage': { ...base, usage: {} }, 'clamp-caches': { ...base, usage: { input_tokens: 12, output_tokens: -1, input_tokens_details: { cached_tokens: 9, cache_write_tokens: 9 } } },
    'unexpected-response': ['not a record'],
  })) add(`${label}-${name}`, model, { responses: [response(data)] });
}
add('copilot-tier-usage', all.find((m) => m.id === 'gpt-6-luna-decisions'), {
  baseUrlOverride: 'http://127.0.0.1/enterprise///', responses: [response({ ...decisionResult, usage: { ...systemUsage, input_tokens: 300000 } })],
});
add('classifier-body-abort', ts, { abort: 'on-response', responses: [{ ...response(systemResult), hold: true }] });
add('classifier-default-retry-count', ts, { options: { maxRetries: undefined }, responses: [
  response('retry this status', 418, { 'x-should-retry': 'true', 'retry-after-ms': '0ms' }),
  response('retry again', 503, { 'retry-after': '0 seconds' }), response(systemResult),
] });
add('classifier-http-blank-error', ts, { responses: [{ ...response(null, 404, {}, 'text/plain'), body: '  ' }] });
add('classifier-http-truncated-error', ts, { responses: [{ ...response(null, 404, {}, 'text/plain'), body: '🌒'.repeat(2001) }] });
add('classifier-detailed-agent-version', ts, { options: { identity: { userAgent: 'detailed', version: '294-fixture' } } });
for (const model of [ts, im]) {
  const label = model.type;
  const ok = response(model === ts ? systemResult : imageResult);
  add(`${label}-missing-key`, model, { ...noRequest, options: { apiKey: '' } });
  add(`${label}-auth-replace`, model, { options: { headers: { Authorization: 'Token replacement', 'X-Example': ' sample ' } } });
  add(`${label}-auth-remove`, model, { options: { headers: { Authorization: null } } });
  add(`${label}-json-http-error`, model, { responses: [response({ error: { message: 'quota', code: 'test' } }, 403)] });
  add(`${label}-plain-http-error`, model, { responses: [{ ...response(null, 502, {}, 'text/plain'), body: ' rejected by the gateway ' }] });
  add(`${label}-invalid-json`, model, { responses: [{ ...response(null), body: '{invalid' }] });
  add(`${label}-abort`, model, { ...noRequest, abort: 'before' });
  add(`${label}-timeout`, model, { responses: [{ wait: true }], options: { timeoutMs: 2200 } });
  add(`${label}-retry`, model, { responses: [response({ error: { message: 'rate limit' } }, 429, { 'retry-after-ms': '0' }), ok], options: { maxRetries: 1 } });
  add(`${label}-retry-after-limit`, model, { responses: [response('try again later', 409, { 'retry-after': '5' })], options: { maxRetries: 1, maxRetryDelayMs: 100 } });
  add(`${label}-retry-refused`, model, { responses: [response('do not retry', 503, { 'x-should-retry': 'false' })], options: { maxRetries: 1 } });
  add(`${label}-payload-hook`, model, { payloadOverride: { changed: 'yes' } });
  add(`${label}-payload-hook-error`, model, { ...noRequest, hookError: 'payload' });
  add(`${label}-response-hook-error`, model, { hookError: 'response' });
}
add('image-header-defaults', { ...im, headers: { Authorization: 'Token model', 'X-Model-Header': 'first' } }, { options: {
  headers: { Authorization: null, 'x-model-header': 'second', Accept: null, 'Content-Type': 'application/custom', 'User-Agent': null, 'x-stainless-retry-count': '3' },
} });
add('image-null-payload', im, { ...noRequest, payloadOverride: null });
add('image-http-false-body', im, { responses: [response(false, 422)] });
add('image-no-content', im, { responses: [{ ...response(null, 204), body: '' }] });
add('image-empty-json', im, { responses: [{ ...response(null), body: '' }] });
add('image-plain-response', im, { responses: [{ ...response(null, 200, {}, 'text/plain'), body: 'plain text' }] });
add('image-uppercase-json', im, { responses: [response(imageResult, 200, {}, 'Application/JSON; charset=utf-8')] });
add('image-invalid-array', im, { responses: [response({ choices: [{ message: { content: 'carry this text', images: {} } }] })] });
add('image-invalid-image-url', im, { responses: [response({ choices: [{ message: { images: [{ image_url: { url: 3 } }] } }] })] });
add('image-null-image-entry', im, { responses: [response({ choices: [{ message: { images: [null] } }] })] });
add('image-options', im, { options: { aspectRatio: '16:9', size: '2K', timeoutMs: 4200, identity: { userAgent: { custom: 'Fixture/1' }, attribution: { name: 'Felan fixture', url: 'https://invalid.example' } } } });
add('image-empty-options', im, { context: { input: [text] }, options: { aspectRatio: '', size: '' } });
add('image-aspect-only', im, { options: { aspectRatio: '4:3' } });
add('image-size-only', im, { options: { size: '1K' } });
add('image-text-only-response', im, { responses: [response({ choices: [{ message: { content: 'only text' } }] })] });
add('image-no-output', im, { responses: [response({ choices: [{ finish_reason: 'stop', message: { content: [] } }], usage: {} })] });
add('image-no-choices', im, { responses: [response({ usage: { completion_tokens: 2 } })] });
add('image-error-code', im, { responses: [response({ error: { message: '  ', code: 123 } })] });
add('image-choice-error', im, { responses: [response({ choices: [{ error: { message: ' first error ' } }], error: { message: 'later error' } })] });
add('image-finish-reason', im, { responses: [response({ choices: [{ finish_reason: 'error', native_finish_reason: 'SAFETY' }] })] });
add('image-finish-reason-matches', im, { responses: [response({ choices: [{ finish_reason: 'length', native_finish_reason: 'length' }] })] });
add('image-malformed-message', im, { responses: [response({ id: 'malformed', choices: [{}] })] });
add('image-missing-token-split', im, { responses: [response({ ...imageResult, usage: { prompt_tokens: 1, completion_tokens: 50, cost: 0.03, is_byok: false } })] });
add('image-invalid-byok-cost', im, { responses: [response({ ...imageResult, usage: { completion_tokens: 5, cost: 0.03, is_byok: true, cost_details: { upstream_inference_cost: -1 } } })] });

add('runtime-success', ts, { runtime: true, context: clf() });
add('runtime-invalid-state', ts, { ...noRequest, runtime: true, context: { state: [], questions } });
add('runtime-state-size', ts, { ...noRequest, runtime: true, context: { state: { text: '🌒'.repeat(8000) }, questions } });
add('runtime-question-size', ts, { ...noRequest, runtime: true, context: { state: { text: 'a'.repeat(31000) }, questions: { q: { ...questions['2'], instructions: 'a'.repeat(1000) } } } });
add('runtime-no-questions', ts, { ...noRequest, runtime: true, context: { state, questions: {} } });
add('runtime-invalid-question-id', ts, { ...noRequest, runtime: true, context: { state, questions: { ['🌒'.repeat(65)]: questions['2'] } } });
add('runtime-invalid-choice', ts, { ...noRequest, runtime: true, context: { state, questions: { q: { ...questions.decision, criteria: { a: 'Only one' } } } } });
add('runtime-invalid-answer', ts, { runtime: true, context: clf(), responses: [response({ ...systemResult, answers: { ...answerMap, '2': { type: 'noul', noul: 2 } } })] });
add('runtime-error-redaction', ts, { runtime: true, context: clf(), responses: [response({ error: 'private upstream error' }, 422)] });
add('runtime-abort', ts, { ...noRequest, runtime: true, context: clf(), abort: 'before' });
const batchQs = Object.fromEntries(Array.from({ length: 17 }, (_, i) => [`q${i}`, { type: 'bool', instructions: 'x'.repeat(3900), criteria: { true: 'yes', false: 'no' } }]));
const batchResult = { answers: Object.fromEntries(Object.keys(batchQs).map((id) => [id, answerMap['2']])), usage: systemUsage };
add('runtime-batches', ts, { runtime: true, requestKeys: ['fixture-first', 'fixture-refreshed'], context: clf([], batchQs), responses: [response(batchResult), response(batchResult)] });

if (llamaOnly) {
  cases.length = 0;
  const model = { type: 'classifier', api: 'llama-cpp-classify', provider: 'llama.cpp', id: 'fixture-chat',
    name: 'Fixture chat', input: ['text'], baseUrl: 'http://127.0.0.1/router/v1///', cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 } };
  const token = (id) => response({ tokens: id });
  const template = response({ prompt: 'rendered prompt< Llama & 🎯 ><think>' });
  const complete = (...entries) => response({ completion_probabilities: [{ top_logprobs: entries.map(([id, logprob]) => ({ id, logprob })) }] });
  const good = complete([101, -5.3], [102, -7.89]);
  const partial = complete([101, -5.3]);
  const setup = [token([13]), token([{ id: 13 }, { id: 101 }]), token([13]), token([13, 102]), template];
  const choice = { type: 'choice', instructions: 'Pick 🎯', criteria: { b: '', a: 'An example' } };
  const bool = { type: 'bool', instructions: 'Test it', criteria: { true: 'Valid', false: 'Invalid' } };
  const score = { type: 'score', instructions: 'Grade it', criteria: ['bad', 'good', 'best'] };
  const err = response({ error: { message: 'refused by fixture' } }, 503);
  function local(name, responses, patch = {}) {
    add(`llama:${name}`, { ...model, id: name }, { context: { state, questions: { answer: choice } }, responses, ...patch });
  }
  local('choice-with-key', [...setup, good], { baseUrlOverride: 'http://127.0.0.1/override//v1///', options: { temperature: 0.6 } });
  local('multi-question', [...setup, good, ...setup, good, ...setup.slice(0, 4), token([13]), token([13, 103]), template,
    complete([101, -7], [102, -8], [103, -6.5]), template, good], {
    options: { apiKey: undefined }, context: { state, questions: { '3': score, '1': choice, '2': bool, last: choice } },
  });
  local('standalone-label', [setup[0], token([13, 9, 10]), ...setup.slice(2), token([101]), good]);
  local('split-label', [setup[0], token([13, 9, 10]), ...setup.slice(2), token([9, 10])]);
  local('duplicate-label', [...setup.slice(0, 3), token([13, 101]), template], { initialWave: 5 });
  local('depth-4096', [...setup, partial, good]);
  local('depth-32768', [...setup, partial, partial, good]);
  local('missing-label', [...setup, partial, partial, partial]);
  local('underflow', [...setup, complete([101, -3.4e38], [102, -1e30])]);
  local('one-underflow', [...setup, complete([101, -3.4e38], [102, -3])]);
  local('image', [], { context: { state, questions: { answer: choice }, images: [png] } });
  local('tokenize-http-error', [...setup.slice(0, 3), err, template], { initialWave: 5 });
  local('template-http-error', [...setup.slice(0, 4), err]);
  local('completion-http-error', [...setup, err]);
  local('completion-retry', [...setup, response({ retry: true }, 503, { 'retry-after-ms': '1' }), good], {
    options: { apiKey: '', maxRetries: 1 },
  });
  local('discard-partial-answers', [...setup, good, template, err], { context: { state, questions: { first: choice, second: choice } } });
  local('malformed-body', [...setup, { ...good, body: '{' }]);
  local('malformed-readout', [...setup, response({ completion_probabilities: [] })]);
  local('abort-before', [], { abort: 'before' });
  local('abort-during', [...setup, { ...good, hold: true }], { abort: 'on-response' });
  local('validate-all', [], { context: { state, questions: { first: choice, invalid: { ...score, criteria: ['one'] } } } });
  local('invalid-temperature', [], { options: { temperature: 0 } });
  const wide = Array.from({ length: 17 }, (_, i) => String.fromCharCode(65 + i));
  local('per-label-depth', [...wide.flatMap((_, i) => [token([13]), token([13, 101 + i])]), template,
    complete(...wide.map((_, i) => [101 + i, -i]))], {
    context: { state, questions: { wide: { ...choice, criteria: Object.fromEntries(wide.map((label) => [label, ''])) } } },
  });
}

const ignored = new Set(['connection', 'accept-language', 'sec-fetch-mode', 'accept-encoding',
  'x-stainless-lang', 'x-stainless-package-version', 'x-stainless-os', 'x-stainless-arch', 'x-stainless-runtime', 'x-stainless-runtime-version']);
const sorted = (entries) => Object.fromEntries(entries.sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0));
const portMarker = '<port>';
let active;
let pending = [];
const server = createServer(async (req, res) => {
  const body = [];
  for await (const chunk of req) body.push(chunk);
  const fixture = active.responses[active.requests.length];
  assert.ok(fixture, `Unexpected request in ${active.name}`);
  assert.equal(req.headers.host, `127.0.0.1:${server.address().port}`);
  const headers = sorted(Object.entries({ ...req.headers, host: `127.0.0.1:${portMarker}` }).filter(([k]) => !ignored.has(k)));
  if (headers['user-agent']?.includes('; node/')) headers['user-agent'] = headers['user-agent'].split(' (')[0] + ' (<runtime>)';
  active.requests.push({ method: req.method, path: req.url, headers, body: Buffer.concat(body).toString('utf8') });
  if (active.initialWave && active.requests.length <= active.initialWave) {
    await new Promise((resolve) => {
      pending.push(resolve);
      if (pending.length === active.initialWave) {
        pending.forEach((ready) => ready());
        pending = [];
      }
    });
  }
  if (fixture.wait) return;
  res.sendDate = false;
  res.writeHead(fixture.status, { connection: 'close', 'content-type': fixture.mime,
    'content-length': Buffer.byteLength(fixture.body), 'x-fixture': 'response', ...fixture.headers });
  if (fixture.hold) res.flushHeaders();
  else res.end(fixture.body);
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const origin = `http://127.0.0.1:${server.address().port}`;
const request = (model, context, options) => {
  if (model.api === 'llama-cpp-classify') return llama(model, context, options);
  if (model.provider === 'cloudflare-workers-ai') return cloudflare.classify(model, context, options);
  if (model.provider === 'github-copilot') return copilot.classify(model, context, options);
  if (model.api === 'openrouter-images') return images(model, context, options);
  return (model.api === 'openai-decisions' ? decisions : typesafe)(model, context, options);
};
try {
  for (const c of cases) {
    active = c;
    const control = new AbortController();
    if (c.abort === 'before') control.abort();
    Object.assign(c, { requests: [], payloads: [], responsesSeen: [] });
    const model = { ...c.model, baseUrl: (c.baseUrlOverride ?? c.model.baseUrl).replace('http://127.0.0.1', origin) };
    const opts = {
      ...c.options, signal: control.signal,
      fetch: (input, init) => {
        assert.equal(new URL(input).origin, origin);
        return fetch(input, { ...init, redirect: 'error' });
      },
      onPayload: (p) => {
        c.payloads.push(structuredClone(p));
        if (c.hookError === 'payload') throw new Error('fixture payload error');
        return c.payloadOverride;
      },
      onResponse: (r) => {
        c.responsesSeen.push(r);
        if (c.abort === 'on-response') control.abort();
        if (c.hookError === 'response') throw new Error('fixture response error');
      },
    };
    if (c.runtime) {
      let nextKey = 0;
      const wrapper = createPiClassifier({ classify: (m, cx, o) => {
        const apiKey = c.requestKeys ? c.requestKeys[nextKey++] : opts.apiKey;
        return request(m, cx, { ...opts, ...o, apiKey });
      } }, model);
      c.canEvaluate = wrapper.canEvaluate(c.context.state, c.context.questions);
      try {
        c.final = await wrapper.classify(c.context.state, c.context.questions, control.signal);
        assert.ok(c.final.metadata.elapsedMs >= 0);
        c.final.metadata.elapsedMs = 0;
      } catch (e) {
        c.final = { error: e.message };
      }
    } else {
      c.final = await request(model, c.context, opts);
      assert.ok(c.final.timestamp > 0);
      c.final.timestamp = 0;
    }
    assert.equal(c.requests.length, c.responses.length, `${c.name}: ${c.final.errorMessage ?? c.final.error}`);
  }
} finally {
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
}

const discovery = [];
if (!llamaOnly) {
  const key = { type: 'api_key', key: 'synthetic-key' };
  const oauth = { type: 'oauth', access: 'synthetic-oauth', refresh: 'synthetic-refresh', expires: 4102444800000 };
  for (const [name, credentials, configured, ambient = {}] of [
    ['none', {}, 'auto'], ['unavailable', {}, 'openai/gpt-6-luna'],
    ['ambient-typesafe', { typesafe: undefined }, 'auto', { TYPESAFE_API_KEY: 'synthetic-key' }],
    ['default', { typesafe: key, openrouter: key, openai: key }, 'auto'],
    ['explicit', { typesafe: key, openrouter: key, openai: key }, 'openai/gpt-6-luna'],
    ['openai-oauth', { openai: oauth, openrouter: key }, 'openai/gpt-6-luna'],
    ['copilot-chat-only', { 'github-copilot': { ...oauth, availableModelIds: ['gpt-6-luna'], availableClassifierModelIds: [] } }, 'auto'],
    ['copilot-allow-list', { 'github-copilot': { ...oauth, availableModelIds: [], availableClassifierModelIds: ['microsoft-decision-1'] } }, 'auto'],
    ['copilot-old-login', { 'github-copilot': oauth }, 'auto'],
    ['copilot-bad-list', { 'github-copilot': { ...oauth, availableClassifierModelIds: [null] } }, 'auto'],
    ['copilot-api-key', { 'github-copilot': key, openai: key }, 'auto'],
    ['jev-preference', { 'cloudflare-workers-ai': { ...key, env: { CLOUDFLARE_ACCOUNT_ID: 'test' } }, opencode: key }, 'auto'],
    ['fallback-missing-or-jev', { 'github-copilot': key, opencode: key }, 'no/such/model'],
  ]) {
    const models = createModels({ credentials: { read: async (id) => credentials[id] },
      authContext: { env: async (name) => ambient[name], fileExists: async () => false, readFile: async () => undefined } });
    for (const p of providers) if (Object.hasOwn(credentials, p.id)) models.setProvider(p);
    const reference = (m) => m && `${m.provider}/${m.id}`;
    const available = await models.getAvailableOfType('classifier');
    const found = selectLocalClassifierModel(available, configured);
    const imageModels = await models.getAvailableOfType('image');
    const checked = await Promise.all(Object.entries(credentials).map(async ([id, c]) => [id, c ?? null, await models.checkAuth(id)]));
    discovery.push({ name, credentials: Object.fromEntries(checked.filter(([, , auth]) => auth).map(([id, c]) => [id, c])), configured,
      available: available.map(reference), imageModels: imageModels.map(reference), selected: reference(found.model) ?? null, warnings: found.warnings });
  }
  for (const [name, ids] of [
    ['auto-case-insensitive-jev', ['x/jev/zero', 'x/ajeV', 'prefix/JEV.9', 'JEV-latest']],
    ['auto-no-mid-path-jev', ['other', 'jev/mid/ajev']],
    ['auto-jev-tied', ['other', 'ns/jev', 'ns/jev-latest']],
  ]) {
    const models = ids.map((id) => ({ ...ts, provider: 'fixture', id }));
    const choice = selectLocalClassifierModel(models);
    discovery.push({ name, models, configured: 'auto', selected: choice.model.id, warnings: choice.warnings });
  }
}
const matrix = [...cases, ...discovery].map((c) => JSON.stringify(c)).join('\n') + '\n';
if (process.argv.includes('--stdout')) process.stdout.write(matrix);
else {
  await writeFile(new URL(llamaOnly ? 'llama.jsonl' : 'matrix.jsonl', import.meta.url), matrix);
  const requests = cases.reduce((n, c) => n + c.requests.length, 0);
  console.log(llamaOnly ? `Recorded ${cases.length} llama.cpp cases and ${requests} requests.`
    : `Recorded ${cases.length} operation cases, ${discovery.length} discovery cases and ${requests} requests for ${all.length} catalog models.`);
}
