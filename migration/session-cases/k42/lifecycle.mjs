import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, realpathSync, utimesSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { protocolTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { cleanup, daemon, isolate, stop } from '../../tools/session-compare/isolation.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';
import { connect } from '../../tools/store-copy/client.mjs';

const [mode, selected] = process.argv.slice(2);
assert(['record', 'compare', 'inspect'].includes(mode) && selected && (mode !== 'record' || selected === 'ts'),
  'Use record ts, compare ts|<binary>, or inspect ts|<binary>.');
assert.equal(process.versions.node, '22.23.4');
setTimeout(() => process.exit(124), 215000).unref();
const binary = selected === 'ts' ? undefined : realpathSync(selected);
const cases = ['parent-close', 'parent-delete', 'shutdown-restart', 'crash-restart'].filter(name =>
  !process.env.FELAN_COMPARE_ONLY || process.env.FELAN_COMPARE_ONLY.split(',').includes(name));
assert(cases.length, 'Unknown case.');

async function until(label, read) {
  const deadline = performance.now() + 10000;
  for (;;) {
    const value = await read();
    if (value) return value;
    assert(performance.now() < deadline, `Timed out waiting for ${label}.`);
    await sleep(30);
  }
}

function sessionDb(i, readOnly, run) {
  const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly });
  try { return run(db); } finally { db.close(); }
}

function rows(i) {
  return sessionDb(i, true, db => db.prepare('SELECT data FROM sessions ORDER BY ord').all().map(row => JSON.parse(row.data)));
}

async function peer(i) {
  const c = await connect(i.resolved.endpoint, AbortSignal.timeout(60000));
  async function send(op, params, session) {
    const reply = await c.request(op, params, session);
    assert.equal(reply.outcome, 'accepted', `${op}: ${JSON.stringify(reply.error)}`);
    return reply.result;
  }
  try {
    await send('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: ['form'], capabilities: [], target: protocolTarget(i.resolved) });
  } catch (error) { c.close(); throw error; }
  return { send, close: c.close };
}

async function capture(name) {
  const i = isolate('jsonl', 'packaged', { git: { script: 'exit 1' } });
  let fixture, client;
  try {
    const cwd = join(i.work, 'bikes');
    mkdirSync(cwd);
    const model = 'gpt-6-luna';
    const setup = Array.from({ length: 6 }, (_, index) => ({
      model: 'script', startDelay: 100, parts: [{ text: `Fixture answer ${index + 1}.` }],
    }));
    fixture = await provider(i, [...setup, { model, connection: 1, startAfter: 'finish', parts: [{ text: 'I reviewed the synthetic evidence.' }] }], [], 'packaged', [], {
      extraProviders: { 'openai-codex': { api: 'openai-codex-responses', models: [{ id: model, reasoning: true }] } },
      settings: { sessionCompaction: { method: 'classifier' }, builtinExtensions: { memory: false, powerline: false, sessionTitle: false } },
    });
    const first = await daemon(i);
    client = await peer(i);
    const ids = [];
    for (let index = 0; index < setup.length; index++) {
      const { sessionId } = await client.send('sessions.create', { cwd });
      ids.push(sessionId);
      const { attachmentId } = await client.send('attach', { expected: first.identity }, sessionId);
      await client.send('prompt', { text: `Remember the synthetic bicycle number ${index + 1}.` }, sessionId);
      await fixture.waitForRequests(index + 1);
      await until('the setup prompt to settle', () => rows(i).some(row => row.id === sessionId && row.run.state === 'idle'));
      await client.send('detach', { attachmentId }, sessionId);
    }
    await stop(first.child);
    client.close();
    const root = ids.pop();
    const evidence = rows(i).filter(row => ids.includes(row.id));
    assert.equal(evidence.length, ids.length);
    const at = Date.parse('2022-01-03T03:04:09.000Z');
    sessionDb(i, false, db => {
      const update = db.prepare('UPDATE sessions SET data = ? WHERE id = ?');
      for (const row of evidence) {
        assert.equal(update.run(JSON.stringify({ ...row, updatedAt: at }), row.id).changes, 1);
        utimesSync(row.piPath, at / 1000, at / 1000);
      }
    });
    const settingsPath = join(i.agent, 'settings.json');
    const settings = JSON.parse(readFileSync(settingsPath, 'utf8'));
    delete settings.builtinExtensions.memory;
    writeFileSync(settingsPath, JSON.stringify(settings));
    const second = await daemon(i, binary);
    client = await peer(i);
    await client.send('attach', { expected: second.identity }, root);
    await fixture.waitForRequests(setup.length + 1);
    const child = await until('the child to be registered and running', () => rows(i)
      .find(row => row.parent === root && row.run.state === 'running'));
    const filter = row => ({ state: row.state, residency: row.residency, run: row.run.state,
      deleted: row.deletedAt !== undefined, transcript: existsSync(row.piPath) });
    const stored = () => {
      const all = rows(i);
      return { root: filter(all.find(row => row.id === root)), child: filter(all.find(row => row.id === child.id)) };
    };
    const before = filter(child);
    let after, restarted, listed;
    if (name.startsWith('parent-')) {
      await client.send(name === 'parent-close' ? 'close' : 'session.delete', {}, root);
      after = stored();
      await stop(second.child);
    } else {
      if (name === 'crash-restart') {
        assert(second.child.kill('SIGKILL'));
        assert.equal((await second.child.done).signal, 'SIGKILL');
      } else {
        assert(second.child.kill('SIGTERM'));
        await until('the daemon to begin draining', async () => (await client.send('host.status', {})).state === 'draining');
        fixture.release('finish');
        const exit = await Promise.race([second.child.done, sleep(10000, undefined, { ref: false })]);
        assert.equal(exit?.code, 0, `Daemon failed graceful stop: ${JSON.stringify(exit)} ${second.child.stderrText}`);
      }
      after = stored();
      client.close();
      const third = await daemon(i, binary);
      restarted = stored();
      client = await peer(i);
      const listing = await client.send('sessions.list', { root });
      listed = listing.entries.some(entry => entry.session === child.id);
      await stop(third.child);
    }
    fixture.verify();
    return { before, after, restarted, listed };
  } finally {
    client?.close();
    fixture?.close();
    await cleanup(i);
  }
}

let matches = 0;
for (const name of cases) {
  try {
    const path = new URL(`${name}.json`, import.meta.url);
    const actual = await capture(name);
    const serialized = `${JSON.stringify(actual, null, 2)}\n`;
    if (mode === 'inspect') console.log(serialized);
    else if (mode === 'record') {
      assert.deepEqual(await capture(name), actual, 'The original did not reproduce its first result.');
      writeFileSync(path, serialized, { flag: 'wx' });
      console.log(`${name}: recorded twice.`);
    } else {
      assert.deepEqual(JSON.parse(serialized), JSON.parse(readFileSync(path, 'utf8')), name);
      console.log(`${name}: matched.`);
    }
    matches++;
  } catch (error) {
    console.error(`${name}: ${error.stack}`);
    process.exitCode = 1;
  }
}
console.log(`${matches}/${cases.length} cases ${mode === 'record' ? 'recorded' : mode === 'compare' ? 'matched' : 'inspected'}.`);
