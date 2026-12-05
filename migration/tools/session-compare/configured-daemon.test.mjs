import assert from 'node:assert/strict';
import { readFileSync, realpathSync } from 'node:fs';
import test from 'node:test';
import { captureScenario } from './capture.mjs';

const selected = process.env.FELAN_TEST_DAEMON;
const enabled = { skip: selected ? false : 'Set FELAN_TEST_DAEMON to ts or an isolated-only binary.' };
const scenario = JSON.parse(readFileSync(new URL('../../session-cases/k18/interaction-hold.json', import.meta.url)));

test('hold policy defers a session form and unblocks its original run', enabled, async () => {
  const bin = selected === 'ts' ? undefined : realpathSync(selected);
  const capture = await captureScenario(scenario, bin, 'k18');
  const frames = capture['server-frames.jsonl'].trim().split('\n').map(line => JSON.parse(line).frame);
  const updates = frames.filter(frame => frame.change?.type === 'interaction.requested').map(frame => frame.change.interaction);
  assert.deepEqual(updates.map(item => item.state), ['waiting', 'deferred']);
  assert.equal(updates[0].id, updates[1].id);
  const requests = capture['provider-requests.jsonl'].trim().split('\n').map(line => JSON.parse(JSON.parse(line).body));
  assert.equal(requests.length, 2);
  assert(requests[1].messages.some(message => message.role === 'tool' && JSON.stringify(message.content).includes(updates[1].id)));
});

const concurrency = JSON.parse(readFileSync(new URL('../../session-cases/k18/subagent-concurrency.json', import.meta.url)));

test('configured subagent concurrency starts the next child only after the running child cancels', enabled, async () => {
  const bin = selected === 'ts' ? undefined : realpathSync(selected);
  await captureScenario(concurrency, bin, 'k18');
});
