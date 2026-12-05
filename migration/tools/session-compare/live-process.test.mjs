import assert from 'node:assert/strict';
import { readFileSync, realpathSync } from 'node:fs';
import test from 'node:test';
import { drive } from './driver.mjs';
import { cleanup, isolate } from './isolation.mjs';
import { provider } from './provider.mjs';

const selected = process.env.FELAN_TEST_DAEMON;
const enabled = { skip: selected ? false : 'Set FELAN_TEST_DAEMON to ts or an isolated-only binary.' };
const base = JSON.parse(readFileSync(new URL('../../session-cases/scenarios/s02.json', import.meta.url)));
async function run(steps, scripts) {
  const bin = selected === 'ts' ? undefined : realpathSync(selected);
  const i = isolate(), art = { client: [], server: [], provider: [] };
  let model;
  try {
    model = await provider(i, scripts, art.provider);
    await drive(i, bin, { steps }, art, model);
    model.verify();
    return art;
  } finally { model?.close(); await cleanup(i); }
}
const processRequest = (op, params) => ({ op: `processes.${op}`, session: '$session', params: { root: '$session', ...params } });
const hello = base.steps[0], attach = base.steps[3];
// The scenario gains gate steps over time, so the idle wait is found by what it waits for, not by its position.
const idle = base.steps.find(step => step.wait?.['change.run.state'] === 'idle');
assert.deepEqual([hello.send.op, attach.send.op, base.steps[4].send.op], ['hello', 'attach', 'prompt']);
assert(idle, 'The base scenario has no idle wait');

test('a held tool step continues under the original run ID after a restart', enabled, async () => {
  const restart = mode => ({ send: { op: 'host.restart', params: { expected: '$identity', mode } } });
  const art = await run([...base.steps.slice(0, 5), { wait: { text: 'Reading.' } },
    { ...restart('hold'), expect: { 'result.held.runs': 1 } }, restart('drain'), { waitForStop: true },
    { restart: true }, hello, { ...attach, expect: { 'result.snapshot.run.id': '$run' } }, { release: 'attached' }, idle,
  ], [{ ...base.provider[0], parts: [{ text: 'Reading.' }, { ...base.provider[0].parts[0], delay: 500 }] },
    { parts: [{ text: 'Continued.', after: 'attached' }] }]);
  const messages = JSON.parse(art.provider[1].body).messages;
  assert.match(JSON.stringify(messages.at(-1)), /Notice from the session host/);
  assert(messages.some(m => m.role === 'tool' && m.tool_call_id === 'call_read'));
});

test('list, read, write and stop the same live background PTY', enabled, async () => {
  const id = { resourceId: '$process' };
  const steps = [...base.steps.slice(0, 5), idle,
    { send: processRequest('list', {}), save: { process: 'result.entries.0.id' }, expect: { 'result.entries.0.kind': 'pty', 'result.entries.0.controllable': true } },
    // A read returns what has arrived. Without this gate the Rust daemon answers before the shell has printed.
    { waitForWorkspaceFile: 'output-written' },
    { send: processRequest('read', { ...id, offset: 0, limit: 5 }), expect: { 'result.data': Buffer.from('ready').toString('base64') } },
    { send: processRequest('write', { ...id, data: Buffer.from('violet\n').toString('base64') }), expect: { 'result.writtenBytes': 7 } },
    { send: processRequest('stop', { ...id, signal: 'SIGTERM' }) },
    { wait: { text: 'Stopped.' } },
  ];
  await run(steps, [{ parts: [{ tool: 'bash', args: { command: 'printf ready; touch output-written; exec cat', background: true, tty: true }, id: 'call_bash' }], finish: 'tool_calls' },
    { parts: [{ text: 'Started.' }] }, { parts: [{ text: 'Stopped.' }] }]);
});

test('list, read and stop the same detached background process without a PTY', enabled, async () => {
  const command = 'printf ready; touch output-written; exec sleep 15';
  const id = { resourceId: '$process' };
  const steps = [...base.steps.slice(0, 5), idle,
    { send: processRequest('list', {}), save: { process: 'result.entries.0.id' }, expect: {
      'result.entries.0.kind': 'detached', 'result.entries.0.state': 'running',
      'result.entries.0.controllable': false, 'result.entries.0.command': command,
    } },
    { waitForWorkspaceFile: 'output-written' },
    { send: processRequest('read', { ...id, offset: 1, limit: 3 }), expect: {
      'result.resourceId': '$process', 'result.data': 'ZWFk', 'result.state': 'running', 'result.nextOffset': 4,
    } },
    { send: processRequest('read', { ...id, offset: 6, limit: 3 }), reject: 'resync_required' },
    { send: processRequest('write', { ...id, data: 'eA==' }), reject: 'unavailable' },
    { send: processRequest('stop', { ...id, signal: 'SIGTERM' }) },
    { wait: { 'change.type': 'process.updated', 'change.process.id': '$process', 'change.process.state': 'exited' } },
    { waitForRequests: 3 },
  ];
  const art = await run(steps, [{ parts: [{ tool: 'bash', args: { command, background: true, tty: false }, id: 'call_bash' }], finish: 'tool_calls' },
    { parts: [{ text: 'Started.' }] }, { parts: [{ text: 'Stopped.' }] }]);
  assert.match(JSON.stringify(JSON.parse(art.provider[2].body).messages.at(-1)), /killed/i);
});
