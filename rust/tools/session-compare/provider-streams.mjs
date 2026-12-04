import { crc32 } from 'node:zlib';

function event(res, type, data = {}) {
  res.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
}

export async function responses(res, model, number, parts, finish, usage, codex, emitEvent = (type, data) => event(res, type, data)) {
  const id = `resp_fixture_${number}`, output = [];
  const emit = (type, data) => emitEvent(`response.${type}`, data);
  emit('created', { response: { id, model, status: 'in_progress', output: [] } });
  for await (const part of parts) {
    const output_index = output.length;
    let item;
    if (part.tool) {
      item = { type: 'function_call', id: `fc_${number}_${output_index}`, call_id: part.id, name: part.tool, arguments: '' };
      emit('output_item.added', { output_index, item });
      const args = JSON.stringify(part.args);
      for (const delta of [args.slice(0, -1), args.slice(-1)]) {
        emit('function_call_arguments.delta', { output_index, item_id: item.id, delta });
      }
      item.arguments = args;
      emit('function_call_arguments.done', { output_index, item_id: item.id, arguments: args });
    } else {
      item = { type: 'message', id: `msg_${number}_${output_index}`, role: 'assistant', content: [] };
      emit('output_item.added', { output_index, item });
      const content = { type: 'output_text', text: '', annotations: [] };
      const position = { output_index, item_id: item.id, content_index: 0 };
      emit('content_part.added', { ...position, part: content });
      emit('output_text.delta', { ...position, delta: part.text });
      content.text = part.text;
      emit('output_text.done', { ...position, text: part.text });
      emit('content_part.done', { ...position, part: content });
      item.content.push(content);
    }
    emit('output_item.done', { output_index, item });
    output.push(item);
  }
  if (res.destroyed) return;
  emit(codex ? 'done' : 'completed', {
    response: {
      id, model, status: 'completed', output,
      ...(codex && { end_turn: finish !== 'tool_calls' }),
      usage: usage ?? { input_tokens: 12, output_tokens: 3, total_tokens: 15 },
    },
  });
}

export async function anthropic(res, model, number, parts, finish, usage) {
  const emit = (type, data) => event(res, type, data);
  const tokens = usage ?? { input_tokens: 12, output_tokens: 3 };
  emit('message_start', { message: {
    id: `msg_fixture_${number}`, type: 'message', role: 'assistant', model, content: [],
    stop_reason: null, stop_sequence: null, usage: { ...tokens, output_tokens: 0 },
  } });
  let index = 0;
  for await (const part of parts) {
    if (part.tool) {
      emit('content_block_start', { index, content_block: { type: 'tool_use', id: part.id, name: part.tool, input: {} } });
      const args = JSON.stringify(part.args);
      for (const partial_json of [args.slice(0, -1), args.slice(-1)]) {
        emit('content_block_delta', { index, delta: { type: 'input_json_delta', partial_json } });
      }
    } else {
      emit('content_block_start', { index, content_block: { type: 'text', text: '' } });
      emit('content_block_delta', { index, delta: { type: 'text_delta', text: part.text } });
    }
    emit('content_block_stop', { index });
    index++;
  }
  if (res.destroyed) return;
  emit('message_delta', {
    delta: { stop_reason: finish === 'tool_calls' ? 'tool_use' : 'end_turn', stop_sequence: null },
    usage: { output_tokens: tokens.output_tokens },
  });
  emit('message_stop');
  res.end();
}

function sse(res, data) {
  res.write(`data: ${JSON.stringify(data)}\n\n`);
}

export async function google(res, model, number, parts, finish, usage) {
  const emit = (candidate, usageMetadata) => sse(res, {
    responseId: `google_fixture_${number}`, modelVersion: model,
    candidates: [{ index: 0, ...candidate }], ...(usageMetadata && { usageMetadata }),
  });
  for await (const part of parts) {
    const content = part.tool
      ? { functionCall: { id: part.id, name: part.tool, args: part.args } }
      : part.thinking ? { text: part.thinking, thought: true } : { text: part.text };
    emit({ content: { role: 'model', parts: [content] } });
  }
  if (res.destroyed) return;
  emit({ finishReason: finish ?? 'STOP' }, usage ?? { promptTokenCount: 12, candidatesTokenCount: 3, totalTokenCount: 15 });
  res.end();
}

export async function mistral(res, model, number, parts, finish, usage) {
  const emit = (delta, finish_reason = null, tokens) => sse(res, {
    id: `mistral_fixture_${number}`, model,
    choices: [{ index: 0, delta, finish_reason }], ...(tokens && { usage: tokens }),
  });
  let toolIndex = 0;
  for await (const part of parts) {
    const delta = part.tool
      ? { tool_calls: [{ index: toolIndex++, id: part.id, type: 'function', function: { name: part.tool, arguments: JSON.stringify(part.args) } }] }
      : part.thinking ? { content: [{ type: 'thinking', thinking: [{ type: 'text', text: part.thinking }] }] }
        : { content: part.text };
    emit(delta);
  }
  if (res.destroyed) return;
  emit({}, finish ?? 'stop', usage ?? { prompt_tokens: 12, completion_tokens: 3, total_tokens: 15 });
  res.end('data: [DONE]\n\n');
}

function awsStringHeader(name, value) {
  const text = Buffer.from(value), key = Buffer.from(name);
  const prefix = Buffer.alloc(key.length + 4);
  prefix[0] = key.length;
  key.copy(prefix, 1);
  prefix[key.length + 1] = 7;
  prefix.writeUInt16BE(text.length, key.length + 2);
  return Buffer.concat([prefix, text]);
}

function awsEvent(type, data) {
  const payload = Buffer.from(JSON.stringify(data));
  const headers = Buffer.concat([
    awsStringHeader(':message-type', 'event'), awsStringHeader(':event-type', type),
    awsStringHeader(':content-type', 'application/json'),
  ]);
  const frame = Buffer.alloc(16 + headers.length + payload.length);
  frame.writeUInt32BE(frame.length, 0);
  frame.writeUInt32BE(headers.length, 4);
  frame.writeUInt32BE(crc32(frame.subarray(0, 8)), 8);
  headers.copy(frame, 12);
  payload.copy(frame, 12 + headers.length);
  frame.writeUInt32BE(crc32(frame.subarray(0, -4)), frame.length - 4);
  return frame;
}

export async function bedrock(res, parts, finish, usage) {
  const emit = (type, data) => res.write(awsEvent(type, data));
  emit('messageStart', { role: 'assistant' });
  let index = 0, textOpen = false;
  const close = () => emit('contentBlockStop', { contentBlockIndex: index++ });
  for await (const part of parts) {
    if (textOpen && (part.tool || part.thinking)) {
      close();
      textOpen = false;
    }
    if (part.tool) {
      emit('contentBlockStart', { contentBlockIndex: index, start: { toolUse: { toolUseId: part.id, name: part.tool } } });
    }
    const delta = part.tool ? { toolUse: { input: JSON.stringify(part.args) } }
      : part.thinking ? { reasoningContent: { text: part.thinking, signature: 'fixture-signature' } }
        : { text: part.text };
    emit('contentBlockDelta', { contentBlockIndex: index, delta });
    if (part.tool || part.thinking) close();
    else textOpen = true;
  }
  if (res.destroyed) return;
  if (textOpen) close();
  emit('messageStop', { stopReason: finish ?? 'end_turn' });
  emit('metadata', { usage: usage ?? { inputTokens: 12, outputTokens: 3, totalTokens: 15 }, metrics: { latencyMs: 120 } });
  res.end();
}
