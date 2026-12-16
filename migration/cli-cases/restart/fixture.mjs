import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { EventEmitter, once } from 'node:events';
import { chmodSync, copyFileSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { createConnection, createServer } from 'node:net';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { newRequestId } from '../../../original/apps/felan/dist/client/client.js';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { cli, fixture, killFixtureGroups, repo, reserve, root, sandbox, start } from '../../tools/cli-compare/isolation.mjs';
import { buildTap } from '../../tools/cli-compare/native-tap.mjs';
import { provider } from '../../tools/session-compare/provider.mjs';

const timeout = () => AbortSignal.timeout(20_000);
const fixtureHost = join(repo, 'migration/session-cases/host.m1.json');
const redirect = fileURLToPath(new URL('./redirect.mjs', import.meta.url));
const cc = '/usr/bin/clang';
export const reply = 'The replacement completed the held run.';
const marker = 'Restart fixture step';
const continued = 'Notice from the session host, not from the user:';
export const holdMessage = 'Waiting for running steps to finish before restarting…';

function socketReader(socket, onFrame) {
  socket.setEncoding('utf8');
  let pending = '';
  socket.on('data', chunk => {
    pending += chunk;
    let index;
    while ((index = pending.indexOf('\n')) >= 0) {
      const frame = JSON.parse(pending.slice(0, index));
      pending = pending.slice(index + 1);
      onFrame(frame);
    }
  });
}
const write = (socket, frame) => socket.write(`${JSON.stringify(frame)}\n`);

function log() {
  const rows = [], changed = new EventEmitter();
  return {
    rows,
    push(row) { rows.push(row); changed.emit('frame'); },
    async wait(predicate, signal = timeout()) {
      for (;;) {
        const row = rows.find(predicate);
        if (row) return row;
        await once(changed, 'frame', { signal });
      }
    },
  };
}

function wire(i, expected) {
  const socket = createConnection(i.endpoint), seen = log();
  const lifetime = new AbortController();
  socket.on('error', error => lifetime.abort(error));
  socket.on('close', () => lifetime.abort(Error('Fixture connection closed')));
  socketReader(socket, frame => seen.push(frame));
  function send(frame) {
    write(socket, frame);
    return seen.wait(reply => reply.re === frame.id, AbortSignal.any([lifetime.signal, timeout()]));
  }
  return {
    seen,
    closed: new Promise(resolve => socket.once('close', resolve)),
    async send(op, params, session) {
      const frame = await send({ v: 1, id: newRequestId(), op, ...(session ? { session } : {}), params });
      assert.equal(frame.outcome, 'accepted', JSON.stringify(frame));
      return frame.result;
    },
    control(op, mode) {
      return send({ control: 1, id: op === 'host.status' ? randomUUID() : newRequestId(), op,
        params: { expected, ...(mode ? { mode } : {}) } });
    },
    close() { socket.destroy(); },
  };
}

async function gate(i, behavior) {
  const seen = log();
  const clients = new Set();
  const server = createServer(front => {
    const back = createConnection(i.endpoint);
    clients.add(front).add(back);
    front.on('error', () => {});
    back.on('error', () => front.destroy());
    front.on('close', () => { clients.delete(front); back.destroy(); });
    back.on('end', () => front.end());
    back.on('close', () => { clients.delete(back); front.end(); });
    const sent = new Map();
    socketReader(front, frame => {
      sent.set(frame.id, frame);
      write(back, frame);
      seen.push({ request: frame });
    });
    socketReader(back, frame => {
      const request = sent.get(frame.re);
      sent.delete(frame.re);
      if (behavior === 'no-hold' && request?.op === 'host.status') {
        const status = frame.control ? frame : frame.result;
        if (status) {
          delete status.holdsRuns;
          if (status.stopModes) status.stopModes = status.stopModes.filter(mode => mode !== 'hold');
        }
      }
      const lost = behavior === 'lost' && request?.control && request.params.mode === 'hold';
      if (lost) front.end();
      else write(front, frame);
      seen.push({ request, response: frame, lost: Boolean(lost) });
    });
  });
  server.listen(i.gate);
  await once(server, 'listening');
  chmodSync(i.gate, 0o600);
  return {
    seen,
    modes: () => seen.rows.filter(({ request: r, response }) => !response && r.control && r.op === 'host.restart').map(({ request: r }) => r.params.mode),
    close() { for (const client of clients) client.destroy(); server.close(); },
  };
}

const tools = [{ text: marker }, { tool: 'read', id: 'tool_restart_read', args: { path: 'fixture.txt' } }];
const question = { tool: 'ask_user', id: 'tool_restart_question', args: { question: 'What should the daemon do?' } };
function steps(kind) {
  if (kind === 'idle') return [];
  if (kind === 'refused') return [{ parts: [question], finish: 'tool_calls' }];
  if (kind === 'control-only') return [{ startAfter: 'step', parts: tools, finish: 'tool_calls' }];
  if (kind === 'force') return [{ parts: [{ text: marker }, { text: reply, after: 'step' }] }];
  if (kind === 'no-hold') return [{ startAfter: 'step', parts: [{ text: reply }] }];
  return [{ startAfter: 'step', parts: tools, finish: 'tool_calls' }, { parts: [{ text: reply }] }];
}

function killGroup(group) {
  try { process.kill(-group, 'SIGKILL'); }
  catch (error) { if (!['ESRCH', 'EPERM'].includes(error.code)) throw error; }
}

export async function setup(kind, binary, daemon, self = false) {
  assert(!self || (binary && !daemon), 'Self launch needs a Rust client with no daemon override');
  const release = reserve(), clients = new Set(), requests = [], sockets = new Set();
  const i = fixture(1, daemon);
  i.env = i.environment;
  if (self) delete i.env.FELAN_DAEMON_COMMAND;
  i.endpoint = join(i.directory, 'runtime/ipc.sock');
  i.gate = join(i.path, 'gate.sock');
  let model, proxy;
  const interrupt = () => { cleanup(); process.exit(1); };
  function cleanup() {
    for (const signal of ['SIGTERM', 'SIGINT']) process.removeListener(signal, interrupt);
    proxy?.close();
    for (const conn of sockets) conn.close();
    model?.close();
    killFixtureGroups(clients, () => {
      const pids = new Set(readdirSync(join(i.path, 'pids')));
      return execFileSync('/bin/ps', ['-axww', '-o', 'pid=,pgid=,stat=,command='], { encoding: 'utf8' }).split('\n').flatMap(row => {
        const [, pid, group, state, command] = /^\s*(\d+)\s+(\d+)\s+(\S+)\s+(.*)$/u.exec(row) ?? [];
        if (!pid || state.startsWith('Z') || !(command.includes(i.directory + ' ') || command.includes(`"${i.directory}"`) || (pids.has(pid) && (command.includes('daemon-wrapper.mjs') || command.includes('daemon-host.js'))))) return [];
        return [{ pid: Number(pid), group: Number(group) }];
      });
    }, killGroup);
    release();
  }
  for (const signal of ['SIGTERM', 'SIGINT']) process.once(signal, interrupt);
  try {
    copyFileSync(fixtureHost, join(i.agent, 'host.json'));
    writeFileSync(join(i.work, 'fixture.txt'), 'The restart fixture read this file.\n');
    writeFileSync(join(i.agent, 'auth.json'), '{}\n', { mode: 0o600 });
    if (daemon) buildTap(root);
    model = await provider(i, steps(kind), requests, 'm1', [], {
      settings: { builtinExtensions: { powerline: false }, compaction: { enabled: false } },
    });
    const port = Number(new URL(JSON.parse(readFileSync(join(i.agent, 'models.json'), 'utf8')).providers.m1.baseUrl).port);
    const profile = sandbox(i, port);
    const gateRule = `\n(allow network-bind network-inbound (local unix-socket (path ${JSON.stringify(i.gate)})))\n(allow network-outbound (remote unix-socket (path ${JSON.stringify(i.gate)})))\n`;
    writeFileSync(profile, readFileSync(profile, 'utf8') + gateRule);
    const plain = binary ? [binary] : [process.execPath, cli];
    const armed = binary ? [process.execPath, redirect, binary] : plain;
    const environment = { ...i.env, C7_ENDPOINT: i.endpoint, C7_GATE: i.gate, C7_DYLIB: join(i.path, 'redirect.dylib'),
      NODE_OPTIONS: binary ? i.env.NODE_OPTIONS : `${i.env.NODE_OPTIONS} --import=${redirect}` };
    if (binary) execFileSync(cc, ['-dynamiclib', '-std=c17', '-Wall', '-Wextra', '-Werror', '-O2', fileURLToPath(new URL('./redirect.c', import.meta.url)), '-o', environment.C7_DYLIB]);
    function command(args, intercepted = false) {
      const [cmd, ...argv] = intercepted ? armed : plain;
      const process = start(intercepted ? { ...i, environment } : i, profile, cmd, [...argv, ...args, '--daemon-runtime', i.directory]);
      clients.add(process.child);
      return Promise.race([process.done.then(result => { clients.delete(process.child); return result; }),
        delay(30_000, undefined, { ref: false }).then(() => assert.fail(`Timed out running ${args.join(' ')}`))]);
    }
    const began = await command(['daemon', 'start']);
    assert.equal(began.code, 0, JSON.stringify(began));
    const initial = wire(i);
    let original;
    try { original = (await hello(initial)).identity.instanceId; }
    finally { initial.close(); }
    proxy = await gate(i, kind);
    const connection = instanceId => {
      const w = wire(i, { namespaceId: i.target.namespaceId, instanceId, agentDir: i.agent, rootSet: [i.directory] });
      sockets.add(w);
      return w;
    };
    async function hello(conn) {
      return conn.send('hello', { clientVersion: FELAN_VERSION, protocol: 1, kind: 'headless', interactionKinds: ['form'], capabilities: [],
        target: { kind: 'isolated', runtimeDir: join(i.directory, 'runtime'), fixtureRoot: i.directory } });
    }
    async function session() {
      const conn = connection(original);
      await hello(conn);
      const { sessionId } = await conn.send('sessions.create', { cwd: i.work });
      await attach(conn, original, sessionId);
      return { conn, sessionId };
    }
    function attach(conn, instanceId, sessionId) {
      return conn.send('attach', { expected: { namespaceId: i.target.namespaceId, instanceId, agentDir: i.agent, rootSet: [i.directory] } }, sessionId);
    }
    async function begin({ conn, sessionId }) {
      const { runId } = await conn.send('prompt', { text: 'Start the restart fixture.' }, sessionId);
      await model.waitForRequests(1);
      if (kind === 'refused') await conn.seen.wait(f => f.change?.type === 'interaction.requested');
      return runId;
    }
    async function runState(conn, sessionId, instanceId) {
      await hello(conn);
      const { snapshot } = await attach(conn, instanceId, sessionId);
      const terminal = ['idle', 'interrupted'];
      if (terminal.includes(snapshot.run.state)) return snapshot.run;
      const { change } = await conn.seen.wait(f => f.change?.type === 'run.updated' && terminal.includes(f.change.run.state));
      return change.run;
    }
    async function state(instanceId, predicate) {
      const until = performance.now() + 10_000;
      do {
        const conn = connection(instanceId);
        try {
          const response = await conn.control('host.status');
          if (predicate(response)) return response;
        } finally { conn.close(); sockets.delete(conn); }
        await delay(20);
      } while (performance.now() < until);
      assert.fail('Daemon did not reach expected control state');
    }
    return { i, profile, env: environment, argv: armed, original, proxy, model, command, connection, hello, session, begin, runState, state, cleanup,
      providerProof: () => requests.map(record => {
        const { messages } = JSON.parse(record.body);
        return { continued: messages.some(message => message.role !== 'system' && JSON.stringify(message.content).includes(continued)),
          toolResult: messages.some(message => message.role === 'tool' && JSON.stringify(message.content).includes('The restart fixture read this file.')) };
      }) };
  } catch (error) {
    cleanup();
    throw error;
  }
}

export function parseInstance(stdout) {
  const match = /Daemon (?:started|restarted) \(([0-9a-f-]{36})\)\./u.exec(stdout);
  assert(match, stdout);
  return match[1];
}

export function parseRestart(result) {
  return { ...result, stdout: result.stdout.replace(/\b[\da-f-]{36}\b/g, '<instance>') };
}
