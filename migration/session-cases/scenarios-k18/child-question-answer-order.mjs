import assert from 'node:assert/strict';
import { capture, keepCapture } from '../../tools/session-compare/capture.mjs';

const [daemon, runs, output, buildPid] = process.argv.slice(2);
assert(daemon === 'ts' || daemon?.startsWith('/'), 'Use ts or an absolute path to the Rust daemon');
assert(/^[1-9]\d*$/.test(runs), 'Specify the number of runs');
const counts = { replyFirst: 0, executionsFirst: 0 };
const rows = text => text.trimEnd().split('\n').map(line => JSON.parse(line));
for (let run = 1; run <= Number(runs); run++) {
  if (buildPid) process.kill(Number(buildPid), 0);
  const files = await capture('child-question-answer', daemon === 'ts' ? undefined : daemon, 'k18', true);
  if (buildPid) process.kill(Number(buildPid), 0);
  keepCapture(output, String(run), files);
  const sent = rows(files['client-frames.jsonl']).filter(row => row.frame.op === 'interaction.answer');
  assert.equal(sent.length, 1);
  const [{ connection, frame: request }] = sent;
  const received = rows(files['server-frames.jsonl']);
  const resolved = received.findIndex(row => row.connection === connection &&
    row.frame.change?.type === 'interaction.resolved' && row.frame.change.interaction.id === request.params.interactionId);
  const reply = received.findIndex(row => row.connection === connection && row.frame.re === request.id);
  assert(resolved >= 0 && reply > resolved);
  assert.equal(received[reply].frame.outcome, 'accepted');
  const executions = received.findIndex((row, i) => i > resolved && row.connection === connection &&
    row.frame.session === request.session && row.frame.change?.type === 'executions.changed');
  assert(executions > resolved);
  const order = reply < executions ? 'replyFirst' : 'executionsFirst';
  counts[order]++;
  console.log(`${run}: ${order} (reply line ${reply + 1}, executions line ${executions + 1})`);
}
console.log(counts);
