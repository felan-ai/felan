import { expect, it } from 'vitest';
import { ConfigValuesSchema, HostVoiceConnectParamsSchema, LIMITS, OPERATION_CATALOG, ProtocolValidationError, parseClientEnvelope, parseOperationResult, parseSchema, utf8Bytes } from '../src/index.js';
import { commandParams, request, results } from './fixtures.js';

const connect = commandParams['host.voice.connect'];
const route = commandParams['host.voice.route'];
const [model] = results['host.voice.models'].models;
const [tool] = route.tools;
const parseConnect = (params: object) => parseClientEnvelope(request('host.voice.connect', params));
const parseRoute = (params: object) => parseClientEnvelope(request('host.voice.route', params));

it('treats voice operations as host-only and keeps them out of durable storage', () => {
  expect(OPERATION_CATALOG['host.voice.models']).toEqual({ scope: 'host', mutation: false, storage: 'none' });
  expect(OPERATION_CATALOG['host.voice.connect']).toEqual({ scope: 'host', mutation: true, storage: 'none' });
  expect(OPERATION_CATALOG['host.voice.route']).toEqual({ scope: 'host', mutation: false, storage: 'none' });
  expect(parseClientEnvelope({ ...request('host.voice.models'), id: 'poll' }).params).toEqual({});
  expect(parseClientEnvelope({ ...request('host.voice.route'), id: 'route' }).params).toEqual(route);
  for (const op of ['host.voice.models', 'host.voice.connect', 'host.voice.route'] as const) {
    expect(() => parseClientEnvelope({ ...request(op), session: 'session' })).toThrowError(ProtocolValidationError);
  }
  expect(() => parseClientEnvelope({ ...request('host.voice.connect'), id: 'not-a-uuid' })).toThrowError(ProtocolValidationError);
});

it('bounds models and voices and rejects unexpected credential fields', () => {
  const unavailable = { ...model, available: false, reason: 'Run /login and choose OpenAI Codex', voices: [] };
  expect(parseOperationResult('host.voice.models', { models: [unavailable] })).toEqual({ models: [unavailable] });
  expect(parseOperationResult('host.voice.models', { models: [] })).toEqual({ models: [] });
  for (const models of [Array(33).fill(model), [{ ...model, voices: Array(33).fill('voice') }], [{ ...model, login: 'login\x1b' }],
    [{ ...model, billing: 'subscription' }], [{ ...model, token: 'synthetic' }]]) {
    expect(() => parseOperationResult('host.voice.models', { models })).toThrowError(ProtocolValidationError);
  }
  expect(() => parseOperationResult('host.voice.connect', { answer: 'v=0', token: 'synthetic' })).toThrowError(ProtocolValidationError);
});

it('bounds SDP in UTF-8 and validates required connect fields', () => {
  const sdp = 'é'.repeat(32_768);
  const params = { ...connect, offer: sdp, session: {} };
  expect(parseConnect(params).params).toEqual(params);
  expect(parseOperationResult('host.voice.connect', { answer: sdp })).toEqual({ answer: sdp });
  const { session: _, ...noSession } = connect;
  for (const invalid of [{ ...connect, offer: '' }, { ...connect, offer: `${sdp}é` }, { ...connect, provider: '' }, { ...connect, model: '' }, { ...connect, voice: '' },
    noSession, { ...connect, instructions: 'Speak briefly.' }, { ...connect, initialItems: [] }, { ...connect, delegation: { instructions: '', tools: [] } }]) {
    expect(() => parseConnect(invalid)).toThrowError(ProtocolValidationError);
  }
  for (const answer of ['', `${sdp}é`]) expect(() => parseOperationResult('host.voice.connect', { answer })).toThrowError(ProtocolValidationError);
});

it('accepts a provider-defined JSON session object up to 64 KiB encoded', () => {
  const overhead = utf8Bytes(JSON.stringify({ data: '' }));
  const text = `${'é'.repeat(Math.floor((65_536 - overhead) / 2))}${'x'.repeat((65_536 - overhead) % 2)}`;
  const exact = { data: text };
  expect(utf8Bytes(JSON.stringify(exact))).toBe(65_536);
  for (const session of [{}, exact, { arbitrary: { nested: [null, true, 1, 'text'] }, instructions: 'i'.repeat(16_385), voice: 'provider-defined' }]) {
    const params = { ...connect, session };
    expect(parseConnect(params).params).toEqual(params);
    expect(parseSchema(HostVoiceConnectParamsSchema, params)).toEqual(params);
  }
  const cycle: Record<string, unknown> = {}; cycle.self = cycle;
  for (const session of [null, [], 'text', 1, true, { data: `${text}x` }, { data: '"'.repeat(32_768) },
    { invalid: NaN }, { invalid: undefined }, { invalid: () => {} }, cycle]) {
    expect(() => parseConnect({ ...connect, session })).toThrowError(ProtocolValidationError);
    expect(() => parseSchema(HostVoiceConnectParamsSchema, { ...connect, session })).toThrowError(ProtocolValidationError);
  }
});

it('accepts nested JSON tool parameters and rejects invalid names, shapes, and sizes', () => {
  const parameters = { type: 'object', properties: { count: { type: 'integer', enum: [0, 1, null] } }, additionalProperties: false };
  const withTool = (value: object) => ({ ...route, tools: [value] });
  const parsed = withTool({ ...tool, name: `${'a-Z_9'.repeat(12)}0_9-`, parameters });
  expect(parseRoute(parsed).params).toEqual(parsed);
  for (const invalid of [{ ...tool, name: '' }, { ...tool, name: 'a'.repeat(65) }, { ...tool, name: 'wrong.name' }, { ...tool, name: 'space name' },
    { ...tool, type: 'http' }, { ...tool, description: 'é'.repeat(2049) }, { ...tool, parameters: [] }, { ...tool, parameters: null },
    { ...tool, parameters: { invalid: NaN } }, { ...tool, parameters: { large: 'x'.repeat(LIMITS.structuredBytes) } }]) {
    expect(() => parseRoute(withTool(invalid))).toThrowError(ProtocolValidationError);
  }
});

it('bounds voice router history and results and rejects unexpected fields', () => {
  const text = 'é'.repeat(8192);
  const call = { type: 'function_call', callId: 'é'.repeat(128), name: 'list_sessions', arguments: text };
  const message = { type: 'message', text };
  const result = { type: 'function_call_output', callId: call.callId, output: text };
  const input = [{ ...message, role: 'user' }, { ...message, role: 'assistant' }, call, result];
  expect(parseRoute({ ...route, input }).params).toEqual({ ...route, input });
  const maxRoute = { ...route, instructions: 'é'.repeat(16_384), tools: Array(32).fill(tool), input: Array(64).fill(route.input[0]) };
  expect(parseRoute(maxRoute).params).toEqual(maxRoute);
  for (const params of [{ ...route, input: [] }, { ...route, input: Array(65).fill(route.input[0]) },
    { ...route, provider: '' }, { ...route, instructions: `${maxRoute.instructions}x` }, { ...route, tools: Array(33).fill(tool) },
    { ...route, token: 'synthetic' }]) expect(() => parseRoute(params)).toThrowError(ProtocolValidationError);
  for (const item of [{ ...message, role: 'system' }, { ...message, role: 'user', text: `${text}x` },
    { ...message, role: 'assistant', secret: 'synthetic' }, { ...call, arguments: `${text}x` },
    { ...call, name: 'bad.name' }, { ...call, name: 'a'.repeat(65) }, { ...result, output: `${text}x` },
    ...['', 'a b', 'a\n', 'a\u009f', `${call.callId}x`].flatMap(callId => [{ ...call, callId }, { ...result, callId }])]) {
    expect(() => parseRoute({ ...route, input: [item] })).toThrowError(ProtocolValidationError);
  }

  const output = [message, ...Array(15).fill(call)];
  expect(parseOperationResult('host.voice.route', { output })).toEqual({ output });
  expect(parseOperationResult('host.voice.route', { output: [] })).toEqual({ output: [] });
  for (const invalid of [[...output, call], [result], [{ ...message, text: `${text}x` }], [{ ...message, role: 'assistant' }],
    [{ ...call, arguments: `${text}x` }], [{ ...call, callId: 'wrong id' }], [{ ...call, token: 'synthetic' }]]) {
    expect(() => parseOperationResult('host.voice.route', { output: invalid })).toThrowError(ProtocolValidationError);
  }
});

it('rejects legacy voice settings in every configuration scope', () => {
  const values = { voice: { model: 'openai-codex/gpt-live-1.1-codex', voice: 'alloy', key: 'f8' } };
  expect(() => parseSchema(ConfigValuesSchema, values)).toThrowError(ProtocolValidationError);
  expect(() => parseOperationResult('config.get', { writable: true, values })).toThrowError(ProtocolValidationError);
  for (const scope of ['global', 'session', 'project']) expect(() => parseClientEnvelope(request('config.set', { scope, values }))).toThrowError(ProtocolValidationError);
  expect(() => parseClientEnvelope(request('sessions.create', { cwd: '/fixture', config: values }))).toThrowError(ProtocolValidationError);
});
