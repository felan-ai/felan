import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { offlineEnvironment } from '../../tools/offline-environment.mjs';
import { account, answer, fixtureModels, offer, route, token } from './fixture.mjs';

assert.equal(process.env.FELAN_COMPARE_SLOT, '8', 'Export FELAN_COMPARE_SLOT=8');
assert.equal(process.versions.node.split('.')[0], '22', 'Use Node 22');
const mode = process.argv[2];
assert(['record', 'check-original'].includes(mode));
const root = mkdtempSync(join(realpathSync('/tmp'), 'felan-k58-provider-slot8-'));
const cases = [];
try {
  const agentDir = join(root, 'agent');
  for (const dir of ['agent', 'home', 'tmp']) mkdirSync(join(root, dir), { mode: 0o700 });
  for (const key of Object.keys(process.env)) delete process.env[key];
  Object.assign(process.env, offlineEnvironment(root), { HOME: join(root, 'home'), FELAN_AGENT_DIR: agentDir, PI_CODING_AGENT_DIR: agentDir, TMPDIR: join(root, 'tmp'), FELAN_COMPARE_SLOT: '8', FELAN_DAEMON_FIXTURE_HOST_IO: '1' });
  const { createHostVoice } = await import('../../../original/apps/felan/dist/providers/host-voice.js');
  const { DaemonConfiguration } = await import('../../../original/apps/felan/dist/providers/configuration.js');
  async function sample(name, call) {
    try { cases.push({ name, result: await call() }); }
    catch (error) { cases.push({ name, error: { message: error.message, ...(error.code ? { code: error.code } : {}) } }); }
  }
  const models = fixtureModels('http://127.0.0.1:1');
  models.completeSimple = async () => answer;
  let response = () => new Response('v=0\r\ns=synthetic answer\r\n', { status: 201 });
  const host = createHostVoice({ models, fetch: async () => response() });
  await sample('models-signed-in', () => host.models());
  models.isUsingSubscription = () => false;
  await sample('models-signed-out', () => host.models());
  await sample('connect-default-voice', () => { const { voice, initialItems, ...params } = offer; return host.connect(params); });
  await sample('connect-unknown-model', () => host.connect({ ...offer, model: 'unknown' }));
  await sample('connect-unknown-voice', () => host.connect({ ...offer, voice: 'unknown' }));
  for (const status of [200, 307, 401, 403, 429, 500]) {
    response = () => new Response(`${token} ${account} synthetic-private-header`, { status });
    await sample(`connect-http-${status}`, () => host.connect(offer));
  }
  response = () => { throw Error(`${token} ${account} synthetic-private-header`); };
  await sample('connect-transport-failure', () => host.connect(offer));
  for (const [name, body] of [['invalid-answer', 'not an SDP'], ['token-echo', `v=0\n${token}`], ['oversized-answer', `v=0\n${'x'.repeat(65536)}`]]) {
    response = () => new Response(body, { status: 201 });
    await sample(name, () => host.connect(offer));
  }
  models.getAuth = async () => undefined;
  await sample('connect-missing-auth', () => host.connect(offer));
  await sample('route-success', () => host.route(route));
  models.completeSimple = async () => { throw Error(`${token} ${account}`); };
  await sample('route-safe-failure', () => host.route(route));
  const configuration = new DaemonConfiguration({ agentDir, definitions: [], assertCurrent() {} });
  for (const scope of ['project', 'session']) await sample(`provider-refuses-${scope}-voice`, () => configuration.set(scope, { voice: { voice: 'cove' } }));
  await sample('provider-refuses-session-override', () => configuration.sessionOverrides({ voice: { voice: 'cove' } }));
  const output = JSON.stringify({ cases }, null, 2) + '\n';
  assert(!output.includes(token) && !output.includes(account));
  assert(cases.filter(row => row.name.startsWith('provider-refuses-')).every(row => row.error?.message === 'Voice uses global configuration.'));
  const path = new URL('./provider-expected.json', import.meta.url);
  if (mode === 'record') writeFileSync(path, output);
  else assert.deepEqual(JSON.parse(output), JSON.parse(readFileSync(path, 'utf8')));
  console.log(`${mode}: ${cases.length} provider cases ${mode === 'record' ? 'recorded' : 'matched'}`);
} finally { rmSync(root, { recursive: true, force: true }); }
