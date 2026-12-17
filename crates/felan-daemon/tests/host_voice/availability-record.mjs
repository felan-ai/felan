import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { offlineEnvironment } from '../../../../migration/tools/offline-environment.mjs';
import { account, fixtureModels, token } from '../../../../migration/session-cases/k58/fixture.mjs';

assert.match(process.env.FELAN_COMPARE_SLOT ?? '', /^[1-9]$/, 'Export FELAN_COMPARE_SLOT=1..9');
assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
const mode = process.argv[2];
assert(['record', 'check-original'].includes(mode), 'Usage: availability-run.mjs record|check-original');
const root = mkdtempSync(join(realpathSync('/tmp'), 'felan-k58-availability-slot8-'));
try {
  for (const dir of ['agent', 'home', 'tmp']) mkdirSync(join(root, dir), { mode: 0o700 });
  const environment = offlineEnvironment(root);
  for (const key of Object.keys(process.env)) delete process.env[key];
  Object.assign(process.env, environment, { HOME: join(root, 'home'), FELAN_AGENT_DIR: join(root, 'agent'), PI_CODING_AGENT_DIR: join(root, 'agent'), TMPDIR: join(root, 'tmp'), FELAN_COMPARE_SLOT: '8', FELAN_DAEMON_FIXTURE_HOST_IO: '1' });
  globalThis.fetch = () => { throw Error('No HTTP requests are permitted in the availability fixture'); };
  const { createHostVoice } = await import('../../../../original/apps/felan/dist/providers/host-voice.js');
  const models = fixtureModels('http://127.0.0.1:1');
  const cases = [];
  for (const [name, check] of [
    ['models-subscription-check-throws-error', () => { throw Error(`${token} ${account}`); }],
    ['models-subscription-check-throws-value', () => { throw { privateDetails: `${token} ${account}` }; }],
  ]) {
    const calls = [];
    models.isUsingSubscription = provider => { calls.push(provider); return check(); };
    try { cases.push({ name, result: await createHostVoice({ models }).models(), calls }); }
    catch (error) { cases.push({ name, error: { message: error.message }, calls }); }
  }
  const output = JSON.stringify({ originalCommit: readFileSync(new URL('../../../../migration/ORIGINAL', import.meta.url), 'utf8').trim(), cases }, null, 2) + '\n';
  assert(!output.includes(token) && !output.includes(account), 'Credential escaped capture');
  const path = new URL('./availability.json', import.meta.url);
  if (mode === 'record') writeFileSync(path, output);
  else assert.deepEqual(JSON.parse(output), JSON.parse(readFileSync(path, 'utf8')));
  console.log(`${mode}: ${cases.length} availability cases ${mode === 'record' ? 'recorded' : 'matched'}`);
} finally { rmSync(root, { recursive: true, force: true }); }
