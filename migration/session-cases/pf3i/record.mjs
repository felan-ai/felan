import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { closeSync, constants, existsSync, openSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as delay } from 'node:timers/promises';
import { launch } from '../../tools/perf-compare/daemon.mjs';
import { cleanup, isolate } from '../../tools/perf-compare/isolation.mjs';
import { create } from '../../tools/perf-compare/workloads.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';

const noticeType = 'felan-background-bash-completion';
const names = ['running', 'finished'];
const reference = new URL('background-processes.json', import.meta.url);
const command = (name) => `printf 'violet output'; read -r gate < gate-${name}; printf ' finished'`;
const scripts = names.flatMap((name) => [
  { model: name, parts: [{ tool: 'bash', id: `bash_${name}`, args: {
    command: command(name), background: true, tty: false,
  } }], finish: 'tool_calls' },
  { model: name, parts: [{ text: 'Started the job.' }] },
  { model: name, parts: [{ text: 'Received the completion notice.' }] },
]);

function rows(fixture, table) {
  assert(['sessions', 'resources'].includes(table));
  const db = new DatabaseSync(join(fixture.agent, 'daemon-control/control.sqlite'), { readOnly: true });
  try { return db.prepare(`SELECT data FROM ${table} ORDER BY ord`).all().map(row => JSON.parse(row.data)); }
  finally { db.close(); }
}

async function waitFor(label, signal, check) {
  const deadline = AbortSignal.any([signal, AbortSignal.timeout(12_000)]);
  for (;;) {
    deadline.throwIfAborted();
    const result = await check();
    if (result) return result;
    await delay(15, undefined, { signal: deadline }).catch((cause) => { throw new Error(`Waiting for ${label}`, { cause }); });
  }
}

function release(path) {
  let fd;
  try { fd = openSync(path, constants.O_WRONLY | constants.O_NONBLOCK); }
  catch (error) { if (error.code === 'ENXIO') return false; throw error; }
  try { writeFileSync(fd, 'go\n'); } finally { closeSync(fd); }
  return true;
}

const processView = ({ kind, state, command, controllable, exitCode }) =>
  ({ kind, state, command, controllable, exitCode });
const page = ({ data, offset, nextOffset, state, exitCode }) =>
  ({ text: Buffer.from(data, 'base64').toString('utf8'), offset, nextOffset, state, exitCode });

async function capture(binary, threads, signal) {
  const fixture = isolate('m1');
  let fake, daemon;
  const gates = new Map(), frames = [];
  try {
    // macOS lacks setsid(1). The launcher still creates a real detached session.
    writeFileSync(join(fixture.root, 'bin/setsid'), '#!/usr/bin/perl\nuse POSIX qw(setsid);\nsetsid() >= 0 or die "setsid: $!\n";\nexec @ARGV or die "exec: $!\n";\n', { mode: 0o700, flag: 'wx' });
    if (binary) fixture.env.FELAN_DAEMON_THREADS = String(threads);
    for (const name of names) {
      const path = join(fixture.work, `gate-${name}`);
      execFileSync('/usr/bin/mkfifo', [path], { timeout: 1_000 });
      gates.set(name, path);
    }
    fake = await provider(fixture, scripts, [], 'm1', [], {
      extraModels: names.map(id => ({ id })),
      settings: { builtinExtensions: { powerline: false, memory: false, sessionTitle: false }, compaction: { enabled: false } },
    });
    const { providers } = JSON.parse(readFileSync(join(fixture.agent, 'models.json'), 'utf8'));
    daemon = await launch(fixture, binary, Number(new URL(providers.m1.baseUrl).port), signal);
    const { client, identity } = daemon;
    client.onFrame({ frame: (frame) => frames.push(frame), reject: () => {} });
    const request = async (op, params, session) => (await client.request(op, params, session)).result;
    const attach = (session) => request('attach', { expected: identity }, session);
    const detach = (session, attachmentId) => request('detach', { attachmentId }, session);
    const list = async (root) => (await request('processes.list', { root }, root)).entries;
    const read = (root, resourceId, offset, limit) => request('processes.read', { root, resourceId, offset, limit }, root);
    const sessionRow = (id) => rows(fixture, 'sessions').find(row => row.id === id);
    const idle = (id) => sessionRow(id)?.run.state === 'idle';
    const work = new Map();
    for (const name of names) {
      const { result: { sessionId } } = await create(fixture, client, name);
      const { attachmentId } = await attach(sessionId);
      const { runId } = await request('prompt', { text: `Start the ${name} background job.` }, sessionId);
      await waitFor('initial run to finish', signal, () => frames.some(frame => frame.session === sessionId &&
        frame.change?.type === 'run.updated' && frame.change.run.id === runId && frame.change.run.state === 'idle'));
      const processes = await list(sessionId);
      assert.equal(processes.length, 1);
      const process = processes[0];
      assert.equal(process.state, 'running', JSON.stringify(process));
      await waitFor('initial process output', signal, async () =>
        (await read(sessionId, process.id, 0, 6)).nextOffset === 6);
      work.set(name, { sessionId, resourceId: process.id, runId, before: processView(process) });
      await detach(sessionId, attachmentId);
    }

    const addDetachedRoot = async () => {
      const { result: { sessionId } } = await create(fixture, client, 'running');
      const { attachmentId } = await attach(sessionId);
      await detach(sessionId, attachmentId);
    };
    for (let i = 0; i < 9; i++) await addDetachedRoot();
    for (const { sessionId } of work.values()) assert.equal(sessionRow(sessionId).residency, 'warm');

    const capture = {};
    for (const [name, { sessionId, resourceId, runId, before }] of work) {
      const path = gates.get(name);
      if (name === 'finished') {
        await waitFor('finished process gate', signal, () => release(path));
        gates.delete(name);
        const resource = rows(fixture, 'resources').find(row => row.id === resourceId);
        assert(resource.reference.startsWith(`${fixture.directory}/`));
        await waitFor('process completion record', signal, () => existsSync(join(dirname(resource.reference), 'completion.json')));
        await waitFor('finish notice continuation', signal, () => idle(sessionId) && sessionRow(sessionId).run.id !== runId);
        await addDetachedRoot();
        assert.equal(sessionRow(sessionId).residency, binary ? 'evicted' : 'warm');
      }
      await attach(sessionId);
      const processes = await list(sessionId);
      assert.deepEqual(processes.map(({ id }) => id), [resourceId]);
      const pages = [page(await read(sessionId, resourceId, 0, 6)), page(await read(sessionId, resourceId, 6, 32))];
      const history = (await attach(sessionId)).snapshot.history.entries;
      const notices = history.filter(message => message.customType === noticeType).map(message => ({
        customType: message.customType,
        sameProcess: message.content.some(part => part.text?.includes(resourceId)),
      }));
      capture[name] = { before, after: processView(processes[0]), pages, notices };
    }
    const running = work.get('running');
    await waitFor('running process gate', signal, () => release(gates.get('running')));
    gates.delete('running');
    await waitFor('running process to finish', signal, () => frames.some(frame => frame.session === running.sessionId &&
      frame.change?.type === 'message.completed' && frame.change.message.role === 'assistant' &&
      frame.change.message.content.some(part => part.text === 'Received the completion notice.')) && idle(running.sessionId));
    fake.verify();
    client.close();
    await daemon.stop();
    return capture;
  } catch (error) {
    if (daemon) console.error(daemon.diagnostics());
    console.error(error);
    throw error;
  } finally {
    for (const path of gates.values()) release(path);
    daemon?.client.close();
    fake?.close();
    await cleanup(fixture);
  }
}

const [mode, selected, workers = '1'] = process.argv.slice(2);
assert((mode === 'record' && selected === 'ts' || mode === 'compare' && selected) && ['1', '4'].includes(workers),
  'Use record ts or compare ts|<binary> [1|4].');
assert.equal(process.versions.node, '22.23.4');
const binary = selected === 'ts' ? undefined : realpathSync(selected);
const controller = new AbortController();
for (const name of ['SIGINT', 'SIGTERM']) process.on(name, () => controller.abort(new Error(name)));
const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(80_000)]);
const expected = mode === 'record' ? await capture(undefined, 1, signal) : JSON.parse(readFileSync(reference, 'utf8'));
const actual = await capture(binary, Number(workers), signal);
assert.deepEqual(JSON.parse(JSON.stringify(actual)), JSON.parse(JSON.stringify(expected)));
if (mode === 'record') writeFileSync(reference, JSON.stringify(expected, null, 2) + '\n', { flag: 'wx' });
console.log(`background-processes: ${mode === 'record' ? 'recorded twice' : 'matched'}`);
