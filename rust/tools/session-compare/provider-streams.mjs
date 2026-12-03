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
