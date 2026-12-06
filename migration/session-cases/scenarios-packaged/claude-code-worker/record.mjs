import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { EventEmitter, once } from 'node:events';
import { copyFileSync, existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';
import { connectLocalIpc } from '../../../../apps/daemon/dist/daemon/ipc.js';
import { protocolTarget } from '../../../../apps/daemon/dist/daemon/target.js';
import { FELAN_VERSION } from '../../../../apps/felan/dist/version.js';
import { cleanup, daemon, isolate, stop } from '../../../tools/session-compare/isolation.mjs';
import { memoryDirectory, retainedMemoryManifest } from '../../../tools/session-compare/memory-fixture.mjs';
import { provider } from '../../../tools/session-compare/provider.mjs';

const args = process.argv.slice(2);
const only = args.find(arg => arg.startsWith('--only='))?.slice(7);
const rust = args.find(arg => arg.startsWith('--daemon-cmd='))?.slice(13);
const write = args.includes('--write');
const inspect = args.includes('--inspect');
const scenarios = ['activated', 'unactivated'];
assert(args.length === Number(Boolean(only)) + Number(Boolean(rust)) + Number(write) + Number(inspect));
assert(!write || (!rust && !inspect), 'Only TypeScript can write references');
assert(!only || scenarios.includes(only));
assert.equal(process.version, 'v22.23.4');

function seedSdk(i) {
  const lock = new URL('../../../../packages/ext-claude-code/src/managed/agent-sdk-package-lock.json', import.meta.url);
  const dependencies = JSON.parse(readFileSync(lock, 'utf8')).packages[''].dependencies;
  const version = dependencies['@anthropic-ai/claude-agent-sdk'];
  const sdk = join(i.agent, 'storage/agent/claude-code', `agent-sdk-${version}`);
  const suffix = process.platform === 'linux' && !process.report.getReport().header.glibcVersionRuntime ? '-musl' : '';
  const platformPackage = `@anthropic-ai/claude-agent-sdk-${process.platform}-${process.arch}${suffix}`;
  for (const [name, packageVersion] of Object.entries({ ...dependencies, [platformPackage]: version })) {
    const dir = join(sdk, 'node_modules', name);
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    writeFileSync(join(dir, 'package.json'), JSON.stringify({ version: packageVersion }), { flag: 'wx' });
  }
  writeFileSync(join(sdk, 'node_modules', platformPackage, 'claude'), '', { flag: 'wx' });
  const stub = readFileSync(new URL('sdk.mjs', import.meta.url), 'utf8').replaceAll('../../fixtures/claude-sdk.mjs', './probe.mjs');
  writeFileSync(join(sdk, 'felan-claude-agent-sdk.mjs'), stub, { flag: 'wx' });
  copyFileSync(new URL('../../fixtures/claude-sdk.mjs', import.meta.url), join(sdk, 'probe.mjs'));
}

function uuid7() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = 0x70 | bytes[6] & 15;
  bytes[8] = 0x80 | bytes[8] & 63;
  const hex = bytes.toString('hex');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

async function client(i, identity) {
  const socket = await connectLocalIpc(i.resolved);
  const events = new EventEmitter(), frames = [];
  socket.on('error', () => socket.destroy());
  createInterface({ input: socket }).on('line', line => {
    frames.push(JSON.parse(line));
    events.emit('frame');
  });
  const wait = async (label, predicate) => {
    const signal = AbortSignal.timeout(10_000);
    try {
      for (;;) {
        const frame = frames.find(predicate);
        if (frame) return frame;
        assert(!socket.destroyed, 'Connection closed');
        await once(events, 'frame', { signal });
      }
    } catch (error) {
      throw Error(`${label}: ${error.message}. Last frame: ${JSON.stringify(frames.at(-1)).slice(-1600)}`);
    }
  };
  const send = async (op, params, session) => {
    const id = uuid7();
    socket.write(JSON.stringify({ v: 1, id, op, params, session }) + '\n');
    return wait(op, frame => frame.re === id);
  };
  const accept = async (...request) => {
    const frame = await send(...request);
    assert.equal(frame.outcome, 'accepted', `${request[0]}: ${JSON.stringify(frame.error)}`);
    return frame.result;
  };
  try {
    await accept('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless',
      interactionKinds: [], capabilities: [], target: protocolTarget(i.resolved) });
    const { sessionId } = await accept('sessions.create', { cwd: i.work });
    const snapshot = (await accept('attach', { expected: identity }, sessionId)).snapshot;
    return {
      sessionId, snapshot, send: (op, params) => send(op, params, sessionId),
      accept: (op, params) => accept(op, params, sessionId),
      async prompt(text) {
        const { runId } = await accept('prompt', { text }, sessionId);
        await wait('parent idle', frame => frame.change?.type === 'run.updated' &&
          frame.change.run.id === runId && frame.change.run.state === 'idle');
        return frames.filter(frame => frame.change?.type === 'message.completed' &&
          frame.change.message.role === 'assistant').at(-1)?.change.message;
      },
      destroy: () => socket.destroy(),
    };
  } catch (error) {
    socket.destroy();
    throw error;
  }
}

async function until(label, read) {
  const deadline = performance.now() + 10_000;
  for (;;) {
    const value = read();
    if (value) return value;
    assert(performance.now() < deadline, label);
    await sleep(20);
  }
}

function exited(pid) {
  try { process.kill(pid, 0); return false; }
  catch (error) { if (error.code !== 'ESRCH') throw error; return true; }
}

async function capture(name, cmd) {
  const active = name === 'activated';
  const sh = value => "'" + value.replaceAll("'", "'\\''") + "'";
  const i = isolate('jsonl', 'packaged', { node: { script: `exec ${sh(realpathSync(process.execPath))} "$@"` }, git: { script: 'exit 1' } });
  const log = join(i.env.HOME, 'claude-queries.jsonl');
  const trace = () => existsSync(log) ? readFileSync(log, 'utf8').trimEnd().split('\n').map(line => JSON.parse(line)) : [];
  const project = memoryDirectory(i.agent, i.work);
  let d, c, p;
  try {
    if (active) seedSdk(i);
    p = await provider(i, active ? [] : [
      { parts: [{ text: 'The bicycle is violet.' }] },
      { parts: [{ tool: 'write', args: { path: '.memory/summary.md', content: '# Memory summary\n\nThe violet bicycle is in the shed.\n' }, id: 'call_worker_write' }], finish: 'tool_calls' },
      { parts: [{ text: 'Updated the memory summary.' }] },
    ], [], 'packaged', [], {
      modelId: active ? 'script' : 'gpt-5.4-mini',
      settings: { builtinExtensions: { powerline: false, sessionTitle: false } },
    });
    d = await daemon(i, cmd);
    c = await client(i, d.identity);
    if (active) await c.accept('set_model', { provider: 'claude-code', id: 'claude-haiku-4-5' });
    const first = await c.prompt('Remember the violet bicycle.');
    assert.match(first.content[0].text, /The bicycle is violet/);
    const state = join(project, 'state.json');
    await until('Parent did not record a checkpoint', () => existsSync(state) && JSON.parse(readFileSync(state, 'utf8')).pending[c.sessionId]);
    await c.accept('command.invoke', { name: 'memory', arguments: 'run' });
    const manifest = await until('Memory worker did not finish', () => {
      if (!existsSync(join(project, 'runs'))) return;
      const manifest = JSON.parse(retainedMemoryManifest(project) ?? 'null');
      if (['completed', 'failed', 'blocked', 'cancelled'].includes(manifest?.status)) return manifest;
    });
    const worker = trace().find(row => row.name === 'worker' && row.event === 'open');
    let workerExited = false;
    if (worker) {
      await until('Worker SDK query did not close', () => trace().some(row =>
        row.pid === worker.pid && row.query === worker.query && row.event === 'close'));
      if (worker.pid !== d.child.pid) await until('Worker SDK helper did not exit', () => exited(worker.pid));
      workerExited = true;
    }
    const second = active ? await c.prompt('Is the violet bicycle still there?') : undefined;
    const events = trace();
    const summary = join(project, 'current/summary.md');
    const observations = {
      workerStatus: manifest.status,
      workerError: manifest.error,
      workerModel: manifest.model,
      summary: existsSync(summary) ? readFileSync(summary, 'utf8') : null,
      secondParentReply: second?.content[0]?.text,
      workerExited,
      queries: events.map(({ name, pid, query, ...event }) => {
        const ordinal = events.filter(row => row.name === name && row.event === 'open')
          .findIndex(row => row.pid === pid && row.query === query) + 1;
        return { name, query: ordinal, ...event };
      }),
    };
    await c.accept('close', {});
    c.destroy();
    await stop(d.child);
    const value = JSON.stringify(observations).replaceAll(i.work, '$cwd')
      .replaceAll(project, '$project').replace(/\$project\/runs\/[a-f0-9-]+\/workspace/g, '$project/runs/$run/workspace');
    return JSON.parse(value);
  } finally {
    c?.destroy();
    await cleanup(i);
    await p?.close();
  }
}

for (const name of scenarios) {
  if (only && only !== name) continue;
  const reference = new URL(`references/${name}.json`, import.meta.url);
  const actual = await capture(name, rust && realpathSync(rust));
  if (inspect) {
    console.log(JSON.stringify(actual, null, 2));
    continue;
  }
  if (write) {
    assert.equal(actual.workerStatus, 'completed', JSON.stringify(actual));
    assert.deepEqual(await capture(name), actual, `${name}: TypeScript did not reproduce`);
    mkdirSync(dirname(reference.pathname), { recursive: true });
    writeFileSync(reference, JSON.stringify(actual, null, 2) + '\n', { flag: 'wx' });
    console.log(`${name} recorded twice`);
  } else {
    assert.deepEqual(actual, JSON.parse(readFileSync(reference, 'utf8')), name);
    console.log(`${name} matched`);
  }
}
