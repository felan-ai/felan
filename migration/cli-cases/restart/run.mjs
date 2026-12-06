import assert from 'node:assert/strict';
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
import { parseArgs } from 'node:util';
import { parseInstance, parseRestart, setup } from './fixture.mjs';

process.title = 'node migration/tools/cli-compare/run.mjs restart fixtures';
const cases = ['control-only', 'active', 'lost', 'refused', 'force', 'no-hold'];
const [mode, ...rest] = process.argv.slice(2);
const { values } = parseArgs({ args: rest, options: {
  only: { type: 'string', multiple: true }, 'client-cmd': { type: 'string' }, 'daemon-cmd': { type: 'string' }, self: { type: 'boolean' },
} });
assert(process.version.startsWith('v22.') && ['record', 'compare'].includes(mode) && values.only?.length);
assert(mode !== 'record' || (!values['client-cmd'] && !values['daemon-cmd'] && !values.self), 'Record from TypeScript only');
for (const name of values.only) assert(cases.includes(name), `Unknown restart case ${name}`);
const binary = values['client-cmd'] && realpathSync(values['client-cmd']);
const daemon = values['daemon-cmd'] && realpathSync(values['daemon-cmd']);

function holdProof(frame) {
  assert(frame);
  return { outcome: frame.outcome, state: frame.state,
    ...(frame.held && { held: { action: frame.held.action, runs: frame.held.runs } }),
    ...(frame.error && { error: frame.error }) };
}

async function capture(name) {
  const h = await setup(name, binary, daemon, values.self);
  try {
    const session = await h.session();
    const runId = await h.begin(session);
    if (name === 'control-only') {
      const client = h.connection(h.original);
      const pending = client.control('host.restart', 'hold');
      pending.catch(() => {});
      await h.state(h.original, frame => frame.state === 'draining' && !frame.held);
      // The provider stays gated past the hello deadline so the test can detect a premature close.
      assert.equal(await Promise.race([pending.then(() => 'replied'), client.closed.then(() => 'closed'), delay(2300, 'pending')]), 'pending');
      h.model.release('step');
      const held = await pending;
      await Promise.race([client.closed, delay(4000, undefined, { ref: false }).then(() => assert.fail('Control-only connection did not close'))]);
      h.model.verify();
      return { hold: holdProof(held), eof: true };
    }
    const restarting = h.command(['daemon', 'restart', ...(name === 'force' ? ['--force'] : [])], true);
    const expected = name === 'force' ? 'force' : name === 'no-hold' ? 'drain' : 'hold';
    const sent = await Promise.race([
      h.proxy.seen.wait(row => !row.response && row.request.op === 'host.restart'),
      restarting.then(value => assert.fail(`Restart exited before ${expected}: ${JSON.stringify(value)}`)),
    ]);
    assert.equal(sent.request.params.mode, expected);
    if (['active', 'lost', 'no-hold'].includes(name)) {
      await h.state(h.original, frame => frame.state === 'draining' && !frame.held);
      h.model.release('step');
    }
    const result = await restarting;
    const modes = h.proxy.modes();
    const hold = h.proxy.seen.rows.find(row => row.response && row.request?.params?.mode === 'hold');
    if (name === 'refused') {
      assert.notEqual(result.code, 0, 'Restart accepted a refused hold');
      const ready = await h.state(h.original, frame => frame.state === 'ready');
      h.model.verify();
      return { modes, hold: holdProof(hold?.response), sameInstance: ready.identity.instanceId === h.original,
        command: parseRestart(result), provider: h.providerProof() };
    }
    assert.equal(result.code, 0, JSON.stringify(result));
    const replacement = parseInstance(result.stdout);
    const replacementState = await h.state(replacement, frame => frame.state === 'ready');
    const state = await h.runState(h.connection(replacement), session.sessionId, replacement);
    h.model.verify();
    return { modes, ...(hold ? { hold: holdProof(hold.response), lost: hold.lost } : {}),
      ...(name === 'lost' && { recoveredFromStatus: h.proxy.seen.rows.some(row => row.request?.op === 'host.status' && Boolean(row.response?.held)) }),
      command: parseRestart(result), replacement: replacementState.identity.instanceId !== h.original, run: { state: state.state, sameId: state.id === runId },
      provider: h.providerProof() };
  } finally { h.cleanup(); }
}

for (const name of values.only) {
  const reference = new URL(`./${name}.json`, import.meta.url);
  try {
    const actual = await capture(name);
    if (mode === 'record') writeFileSync(reference, `${JSON.stringify(actual, null, 2)}\n`, { flag: 'wx' });
    else assert.deepEqual(actual, JSON.parse(readFileSync(reference, 'utf8')));
    console.log(`${mode === 'record' ? 'RECORDED' : 'PASS'} ${name}`);
  } catch (error) {
    console.error(`FAIL ${name}: ${error.stack}`);
    process.exitCode = 1;
  }
}
