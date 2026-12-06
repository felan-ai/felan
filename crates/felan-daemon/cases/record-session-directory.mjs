import assert from 'node:assert/strict';
import { chmodSync, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { cleanup, isolate } from '../../../migration/tools/session-compare/isolation.mjs';
import { drive } from '../../../migration/tools/session-compare/driver.mjs';
import { provider } from '../../../migration/tools/session-compare/provider.mjs';

const cases = new URL('../../../migration/session-cases/scenarios/session-directory/', import.meta.url);
const scenario = JSON.parse(readFileSync(new URL('admission.json', cases), 'utf8'));
const reference = new URL('reference.json', cases);
const [action, flag, daemon, ...extra] = process.argv.slice(2);
assert(!extra.length && ['record', 'compare'].includes(action));
assert((flag === '--daemon' && daemon === 'ts') || (action === 'compare' && flag === '--daemon-cmd' && daemon));
const command = flag === '--daemon-cmd' ? realpathSync(daemon) : undefined;

async function capture() {
  const i = isolate('jsonl', 'm1', {});
  const art = { client: [], server: [], provider: [] };
  let scripted;
  try {
    const shared = join(i.agent, 'shared');
    const first = join(i.agent, 'private');
    const fresh = join(first, 'nested');
    const unsafe = join(shared, 'nested', 'sessions');
    mkdirSync(shared, { mode: 0o700 });
    chmodSync(shared, 0o777);
    assert(!existsSync(first));
    scripted = await provider(i, [], art.provider, 'm1');
    await drive(i, command, { ...scenario, variablesByHost: { m1: { fresh, unsafe } } }, art, scripted);
    scripted.verify();
    const requests = art.client.map(line => JSON.parse(line).frame).filter(frame => frame.op === 'sessions.create');
    const frames = art.server.map(line => JSON.parse(line).frame);
    const [accepted, rejected] = requests.map(request => frames.find(frame => frame.re === request.id));
    const files = readdirSync(fresh);
    assert.equal(files.length, 1);
    const path = join(fresh, files[0]);
    const lines = readFileSync(path, 'utf8').trimEnd().split('\n').map(line => JSON.parse(line));
    const modes = [first, fresh, path].map(item => (lstatSync(item).mode & 0o777).toString(8));
    return {
      accepted: accepted.outcome,
      entries: lines.map(row => row.type),
      matchingSessionId: accepted.result.sessionId === lines[0].id,
      modes,
      rejected: rejected.outcome,
      error: rejected.error,
      refusedParentEntries: readdirSync(shared),
    };
  } finally {
    await cleanup(i);
    await scripted?.close();
  }
}

const actual = await capture();
if (action === 'record') {
  assert.deepEqual(actual, await capture());
  writeFileSync(reference, JSON.stringify(actual, null, 2) + '\n', { flag: 'wx' });
} else {
  assert.deepEqual(actual, JSON.parse(readFileSync(reference, 'utf8')));
}
console.log(`session-directory-admission ${action === 'record' ? 'verified twice' : 'matched'}`);
