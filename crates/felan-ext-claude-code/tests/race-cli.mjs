import { basename } from 'node:path';
import { liveCli } from './live-cli.mjs';

export function raceCli(api) {
  const { script: { name }, generation, cwd, send, init, answer, trace, openMcp, rpc, wait, fail, reject, ok } = api;
  if (name === 'queue-interleaved') return liveCli(api);
  const failure = message => send({ type: 'result', subtype: 'error_during_execution', errors: [message] });
  const usage = (utilization, status = 'allowed') => send({ type: 'rate_limit_event', rate_limit_info: {
    status, rateLimitType: 'five_hour', resetsAt: 1789770600, unifiedWindows: { five_hour: { utilization, resetsAt: 1789770600 } },
  } });
  const stream = event => send({ type: 'stream_event', event });
  const orphan = name.startsWith('orphan-') && name !== 'orphan-start';
  const rate = name.startsWith('rate-') && generation === 1;
  const steer = name.startsWith('steer') && generation === 1;
  const rewrite = name.startsWith('rewrite') && name !== 'rewrite-before-query' && generation <= (
    ['rewrite-twice', 'rewrite-siblings', 'rewrite-late-result', 'rewrite-both', 'rewrite-unattributed'].includes(name) ? 2 : 1
  );
  return {
    async user(_, turn) {
      if (name.startsWith('summary')) {
        if (await wait('summary')) answer(`Summary in ${basename(cwd)}`);
        return;
      }
      await openMcp();
      init(name === 'effort-report' ? { per_turn_effort_active: generation === 2 } : undefined);
      if (name.startsWith('late-') && generation === 1) {
        if (!await wait('late')) return;
        if (name === 'late-error') { fail('Late failure'); return; }
        if (name === 'late-abort') return;
      }
      if (name === 'failed-retry' && generation === 1) { failure('offline'); return; }
      if (name === 'rate-rejected-followup' && generation === 2) { failure('unrelated failure'); return; }
      if (name === 'cross-child' && turn === 1 && !await wait(generation === 1 ? 'late' : 'child')) return;
      if (turn !== 1 || !((orphan && (generation === 1 || name === 'orphan-failed' && generation === 2)) || rate || rewrite || steer)) {
        answer(`Answer ${generation}.${turn}`);
        return;
      }

      const id = `toolu_${generation}`;
      send({ type: 'assistant', message: { id: `tool-${generation}`, content: [
        { type: 'tool_use', id, name: 'mcp__custom-tools__read', input: { file_path: id } },
      ] } });
      const pending = rpc('tools/call', { name: 'read', arguments: { file_path: id }, _meta: { 'claudecode/toolUseId': id } });
      await rpc('ping');
      if (rate) {
        usage(0.05);
        usage(0.1);
        if (name === 'rate-rejected-followup') usage(0.15, 'rejected');
      }
      trace({ parked: id });
      if (name === 'orphan-late') {
        if (await wait('late')) { failure('failure between streams'); fail('Claude Code exited after reporting the failure'); }
        return;
      }
      const aborted = (orphan && generation === 1) || name === 'rate-aborted';
      const rewritten = rewrite && name !== 'rewrite-unattributed' && (
        generation === 1 || name === 'rewrite-twice' || name === 'rewrite-both'
      );
      if (aborted || rewritten || name === 'steer-rejected') return;
      const outcome = await Promise.race([pending, api.ended]);
      if (!outcome) return;
      trace({ tool: id, result: outcome });
      if (name === 'orphan-failed' && generation === 2) { fail('rate limit (five_hour)'); return; }
      if (rate) {
        if (name === 'rate-rejected-followup') { failure('out of extra usage'); return; }
        stream({ type: 'message_start', message: { id: 'msg_text', usage: {} } });
        stream({ type: 'content_block_start', index: 0, content_block: { type: 'text', text: '' } });
        stream({ type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text: 'done' } });
        stream({ type: 'content_block_stop', index: 0 });
        stream({ type: 'message_delta', delta: { stop_reason: 'end_turn' }, usage: {} });
        stream({ type: 'message_stop' });
        usage(0.2);
        answer('done');
        return;
      }
      answer('Tool answer');
      if (name === 'steer-undrained') answer('Undrained answer');
    },
    steer(row) { trace({ steer: row }); },
    async control(id, request) {
      if (request.subtype === 'get_settings' && name === 'steer-rejected') {
        reject(id, 'Fixture rejected steer');
        return true;
      }
      if (request.subtype === 'apply_flag_settings' && name === 'cancel-effort') {
        if (await wait('effort')) ok(id);
        return true;
      }
      return false;
    },
    async close() {
      if (name === 'rewrite-late-result' && generation === 1) answer('Abandoned answer');
      if (name === 'cancel-retire' && generation === 1) await wait('retire', true);
    },
  };
}
