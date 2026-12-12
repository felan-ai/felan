export function recoveryCli({ script: { name }, generation, init, send, answer, fail, reject, wait, openMcp }) {
  return {
    async user(_, turn) {
      if (name === 'exit-before-answer' && generation === 1 && turn === 2) {
        fail('Claude Code stopped before its answer');
        return;
      }
      await openMcp();
      init();
      if (generation === 1 && turn === 2) {
        if (name === 'abort-response') {
          for (const event of [
            { type: 'message_start', message: { id: 'partial', usage: {} } },
            { type: 'content_block_start', index: 0, content_block: { type: 'text', text: '' } },
            { type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text: 'unfinished' } },
          ]) send({ type: 'stream_event', event });
          return;
        }
      }
      answer(`Answer ${generation}.${turn}`);
      if (generation === 1 && ['idle-failure', 'stale'].includes(name) && await wait('idle')) {
        if (name === 'stale') {
          send({ type: 'assistant', message: { id: 'stray', content: [{ type: 'text', text: 'Unprompted.' }] } });
        } else fail('Claude Code stopped while idle');
      }
    },
    control(id, request) {
      if (generation !== 1 || request.subtype !== 'apply_flag_settings') return false;
      if (name === 'effort-timeout') return true;
      if (name === 'effort-stray') send({ type: 'system', subtype: 'status', status: null });
      if (name === 'effort-failure' || name === 'effort-stray') {
        reject(id, 'rejected');
        return true;
      }
      return false;
    },
  };
}
