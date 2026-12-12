import assert from 'node:assert/strict';
import { pkg, recording, withCliFixture } from './legacy-cli-fixture.mjs';

await withCliFixture(async ({ configure, toolQuery }) => {
  const { createToolServer } = await import(new URL('dist/bridge/mcp-server.js', pkg));
  const { makePromptStream, userMessage } = await import(new URL('dist/bridge/prompt-stream.js', pkg));
  const prop = { type: 'string', enum: ['a', 'b'] };
  const a = { type: 'object', properties: { x: prop }, required: ['x'] };
  const b = { type: 'object', properties: { y: prop }, required: ['y'] };
  const schemas = {
    nested: { type: 'object', properties: { items: { type: 'array', items: a }, choice: { anyOf: [a, b] }, nested: b }, required: ['items'] },
    any: { ...a, anyOf: [a, b] },
    all: { ...a, allOf: [b] },
    refs: { type: 'object', $defs: { a, b }, oneOf: [{ $ref: '#/$defs/a' }, { $ref: '#/$defs/b' }] },
    bad: { type: 'integer' },
  };
  const tools = Object.entries(schemas).map(([name, inputSchema]) => ({ name, inputSchema, description: `Tool ${name}`,
    handler: async toolCallId => ({ content: [{ type: 'text', text: `${name}:${toolCallId}` }], isError: name === 'nested', toolCallId }),
  }));
  const calls = [['nested', 'second'], ['any', 'first'], ['nested', null], ['unknown', 'unserved']];
  const { trace } = await configure('helper', { mode: 'tool', steps: calls.flatMap(([name, id], index) => [
    { call: { name, id, key: index } }, { reply: index },
  ]) });
  const errors = {};
  try { createToolServer('custom-tools', tools.slice(-1)); }
  catch (error) { errors.badSchema = error.message; }
  assert(errors.badSchema);
  await toolQuery({ 'custom-tools': createToolServer('custom-tools', tools.slice(0, -1)) });
  const rows = await trace();
  const catalog = rows.find(row => row.tools).tools;
  const responses = rows.filter(row => typeof row.reply === 'number').map(row => ({ call: calls[row.reply], response: row.result }));
  assert.equal(responses.length, calls.length);

  const prompt = {};
  async function outcome(name, fn) {
    try { prompt[name] = { result: await fn() }; }
    catch (error) { prompt[name] = { error: error.message }; }
  }
  const message = userMessage([{ type: 'text', text: 'input' }], 'next');
  const stream = makePromptStream(), iterator = stream.stream[Symbol.asyncIterator]();
  let ack = false;
  const first = stream.push(message).then(() => { ack = true; });
  prompt.first = (await iterator.next()).value;
  prompt.beforeAck = ack;
  const second = stream.push(userMessage([{ type: 'text', text: 'second' }]));
  prompt.second = (await iterator.next()).value;
  await first;
  prompt.afterAck = ack;
  stream.end();
  prompt.ended = (await iterator.next()).done;
  await second;
  await outcome('after-end', () => stream.push(message));

  const failed = makePromptStream(), failureIterator = failed.stream[Symbol.asyncIterator]();
  const active = outcome('inflight-failure', () => failed.push(message));
  await failureIterator.next();
  const queued = outcome('queued-failure', () => failed.push(message));
  failed.fail(Error('first failure'));
  failed.fail(Error('second failure'));
  await Promise.all([active, queued]);
  await outcome('late-failure', () => failed.push(message));

  const abandoned = makePromptStream(), abandonedIterator = abandoned.stream[Symbol.asyncIterator]();
  const pending = outcome('abandon', () => abandoned.push(message));
  await abandonedIterator.next();
  await abandonedIterator.return();
  await pending;
  await outcome('after-abandon', () => abandoned.push(message));

  await recording('helper-cases', { catalog, responses, errors, prompt }, catalog.length + responses.length + Object.keys(errors).length + Object.keys(prompt).length);
});
