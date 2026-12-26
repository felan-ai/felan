import { expect, it } from 'vitest';
import { LIMITS, OPERATION_CATALOG, ProtocolValidationError, parseClientEnvelope, parseOperationResult } from '../src/index.js';
import { commandParams, request } from './fixtures.js';

const parse = (params: object) => parseClientEnvelope({ ...request('host.model.invoke', params), id: 'invoke' });

it('invokes a model as a non-durable host operation without a session', () => {
  expect(OPERATION_CATALOG['host.model.invoke']).toEqual({ scope: 'host', mutation: false, storage: 'none' });
  expect(parse(commandParams['host.model.invoke']).params).toEqual(commandParams['host.model.invoke']);
  expect(parse({ input: 'Hello' }).params).toEqual({ input: 'Hello' });
  expect(() => parseClientEnvelope({ ...request('host.model.invoke'), session: 'session' })).toThrowError(ProtocolValidationError);
});

it('bounds the input and the instructions', () => {
  expect(parse({ input: 'a'.repeat(LIMITS.modelInputBytes) }).op).toBe('host.model.invoke');
  for (const params of [{}, { input: '' }, { input: 'a'.repeat(LIMITS.modelInputBytes + 1) }, { input: 'é'.repeat(LIMITS.modelInputBytes / 2 + 1) },
    { input: 'Hello', instructions: 'a'.repeat(LIMITS.instructionsBytes + 1) }, { input: 'Hello', model: { provider: 'fixture' } }]) {
    expect(() => parse(params)).toThrowError(ProtocolValidationError);
  }
});

it('returns the text with the model that wrote it', () => {
  const result = { text: 'fix: cap the retry delay', model: { provider: 'fixture', id: 'small' } };
  expect(parseOperationResult('host.model.invoke', result)).toEqual(result);
  for (const invalid of [{ text: 'Hello' }, { model: result.model }, { ...result, text: 1 }]) {
    expect(() => parseOperationResult('host.model.invoke', invalid)).toThrowError(ProtocolValidationError);
  }
});
