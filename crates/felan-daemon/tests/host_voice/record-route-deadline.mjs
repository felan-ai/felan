import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { createHostVoice } from '../../../../original/apps/felan/dist/providers/host-voice.js';

assert.equal(process.versions.node, '22.23.4');
assert.match(process.env.FELAN_COMPARE_SLOT ?? '', /^[1-9]$/, 'Export FELAN_COMPARE_SLOT=1..9');
const mode = process.argv[2];
assert(['record', 'check'].includes(mode));
const provider = 'openai-codex';
const params = { provider, instructions: 'Answer briefly.', tools: [], input: [{ type: 'message', role: 'user', text: 'Hello' }] };
const model = { provider, id: 'gpt-6.1-sol', api: 'openai-codex-responses' };
const reply = { role: 'assistant', ...model, model: model.id, content: [{ type: 'text', text: 'Hello' }], stopReason: 'stop', timestamp: 0, usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } } };
const timeout = AbortSignal.timeout;
const cases = [];
try {
  for (const stage of ['catalog', 'completion', 'completion-before-deadline']) {
    let now = 0, deadline, controller, settle, pending = true, operationSignal;
    AbortSignal.timeout = ms => { deadline = ms; controller = new AbortController(); return controller.signal; };
    let enter;
    const entered = new Promise(resolve => { enter = resolve; });
    const held = signal => { operationSignal = signal; enter(); return new Promise((resolve, reject) => { settle = resolve; signal.addEventListener('abort', () => reject(new Error('synthetic private failure')), { once: true }); }); };
    const host = createHostVoice({ models: {
      getAvailable: async (_provider, options) => stage === 'catalog' ? held(options.signal) : [model],
      completeSimple: async (_model, _context, options) => held(options.signal),
    } });
    const result = host.route(params).then(result => ({ result }), error => ({ error: error.message })).then(value => { pending = false; return value; });
    await entered;
    now = 44999;
    const before = { atMs: now, pending, aborted: operationSignal.aborted };
    if (stage === 'completion-before-deadline') settle(reply);
    else { now = 45000; if (now >= deadline) controller.abort(new DOMException('The operation was aborted due to timeout', 'TimeoutError')); }
    const expected = await result;
    cases.push({ name: stage, params, reply, deadlineMs: deadline, before, atMs: now, operationAborted: operationSignal.aborted, expected });
  }
} finally { AbortSignal.timeout = timeout; }
const output = JSON.stringify({ cases }, null, 2) + '\n';
const path = new URL('./route-deadline.json', import.meta.url);
if (mode === 'record') await writeFile(path, output);
else assert.deepEqual(JSON.parse(output), JSON.parse(await readFile(path, 'utf8')));
console.log(`${mode}: ${cases.length} controlled-clock route cases ${mode === 'record' ? 'recorded' : 'matched'}`);
