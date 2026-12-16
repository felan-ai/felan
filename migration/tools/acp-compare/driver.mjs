import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { EventEmitter, once } from 'node:events';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { join } from 'node:path';
import { StringDecoder } from 'node:string_decoder';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { cli, paths, reserve } from './isolation.mjs';
import { thoughtProxy } from './thoughts.mjs';
import { readTap } from '../cli-compare/native-tap.mjs';
import { provider } from '../session-compare/provider.mjs';

const timeout = () => AbortSignal.timeout(15_000);
const jsonl = rows => rows.map(row => JSON.stringify(row) + '\n').join('');
const field = (value, path) => path.split('.').reduce((node, key) => node?.[key], value);
const matches = (value, expected) => expected !== null && typeof expected === 'object' && !Array.isArray(expected)
  ? value !== null && typeof value === 'object' && Object.entries(expected).every(([key, target]) => matches(value[key], target))
  : JSON.stringify(value) === JSON.stringify(expected);
const missing = (file) => {
  try { return readFileSync(file, 'utf8'); }
  catch (error) { if (error.code !== 'ENOENT') throw error; return ''; }
};

function expand(value, vars) {
  if (typeof value === 'string') {
    return value.replace(/\$\{([\w-]+)\}/g, (_, key) => {
      assert(vars.has(key), `No value for \${${key}}`);
      return vars.get(key);
    });
  }
  if (Array.isArray(value)) return value.map(item => expand(item, vars));
  if (value && typeof value === 'object') {
    if (Object.hasOwn(value, '$ref')) {
      assert(Object.keys(value).length === 1 && vars.has(value.$ref), `No value for ${value.$ref}`);
      return vars.get(value.$ref);
    }
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, expand(item, vars)]));
  }
  return value;
}

function until(promise, signal) {
  return new Promise((resolve, reject) => {
    signal.throwIfAborted();
    const cancel = () => reject(signal.reason);
    signal.addEventListener('abort', cancel, { once: true });
    promise.then(resolve, reject).finally(() => signal.removeEventListener('abort', cancel));
  });
}

function start(scenario, env, client) {
  const args = [...(client === 'ts' ? [cli] : []), 'acp', ...(scenario.login ? ['login'] : []), '--daemon-runtime', paths.rt];
  let argv = [client === 'ts' ? process.execPath : client, ...args];
  if (scenario.login === 'tty') argv = ['/usr/bin/python3', fileURLToPath(new URL('./terminal.py', import.meta.url)), ...argv];
  const child = spawn('/usr/bin/sandbox-exec', ['-f', paths.profile, ...argv], {
    cwd: paths.work, env, detached: true, stdio: ['pipe', 'pipe', 'pipe'],
  });
  const done = once(child, 'close');
  done.catch(() => {});
  return { child, done };
}

export function drive(scenario, child, model, artifacts, abort) {
  const vars = new Map(Object.entries(paths));
  const events = new EventEmitter(), messages = [], exchange = [], input = [];
  const decoder = new StringDecoder('utf8');
  let stderr = '', stdout = '', pending = '', invalid, at = 0, textAt = 0, ended = false;
  child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
  child.stdin.on('error', error => { invalid ??= error; events.emit('progress'); });
  child.stdout.on('data', chunk => {
    const text = decoder.write(chunk);
    if (scenario.login) stdout += text;
    else {
      pending += text;
      let start = 0;
      for (let end; (end = pending.indexOf('\n', start)) !== -1; start = end + 1) {
        const line = pending.slice(start, end);
        exchange.push(`{"side":"agent","message":${line}}\n`);
        try { messages.push(JSON.parse(line)); }
        catch (error) { invalid ??= Error(`Invalid ACP output: ${JSON.stringify(line)}`, { cause: error }); }
      }
      pending = pending.slice(start);
    }
    events.emit('progress');
  });
  child.stdout.once('end', () => { ended = true; events.emit('progress'); });
  child.once('error', error => { invalid ??= error; events.emit('progress'); });
  async function wait(find, description) {
    const signal = AbortSignal.any([timeout(), abort]);
    for (;;) {
      if (invalid) throw invalid;
      const value = find();
      if (value !== undefined) return value;
      assert(!ended, `Client closed before ${description}`);
      await once(events, 'progress', { signal }).catch(error => { throw Error(`Waiting for ${description}: ${error.message}`); });
    }
  }
  return {
    async run() {
      for (const raw of scenario.steps) {
        abort.throwIfAborted();
        const step = expand(raw, vars);
        if (step.replyDelayMs !== undefined) {
          assert(step.reply && !step.send && Number.isSafeInteger(step.replyDelayMs) &&
            step.replyDelayMs >= 0 && step.replyDelayMs <= 2147483647, 'replyDelayMs requires a reply and a nonnegative timer-safe integer.');
          await sleep(step.replyDelayMs, undefined, { signal: abort });
        }
        if (step.send || step.reply) {
          const message = { jsonrpc: '2.0', ...(step.send ?? step.reply) };
          const wire = JSON.stringify(message);
          exchange.push(`{"side":"editor","message":${wire}}\n`);
          child.stdin.write(wire + '\n');
        } else if (step.wait) {
          const message = await wait(() => {
            for (; at < messages.length; at++) {
              const message = messages[at];
              if (matches(message, step.wait)) { at++; return message; }
              if (step.wait.id !== undefined && message.id === step.wait.id && !message.method) {
                throw Error(`Unexpected reply: ${JSON.stringify(message)}`);
              }
            }
          }, JSON.stringify(step.wait));
          for (const [name, path] of Object.entries(step.save ?? {})) {
            const value = field(message, path);
            assert.notEqual(value, undefined, `Field ${path} was not in the message`);
            vars.set(name, value);
          }
        } else if (step.providerRequests) {
          await until(model.waitForRequests(step.providerRequests), AbortSignal.any([timeout(), abort]));
        } else if (step.release) model.release(step.release);
        else if (step.waitText) {
          await wait(() => {
            const index = stdout.indexOf(step.waitText, textAt);
            if (index >= 0) { textAt = index + step.waitText.length; return true; }
          }, JSON.stringify(step.waitText));
        } else if (step.choose) {
          const choice = await wait(() => {
            const prompt = 'Selection (Enter to cancel): ';
            const index = stdout.indexOf(prompt, textAt);
            if (index < 0) return;
            const menu = stdout.slice(textAt, index);
            const options = [...menu.matchAll(/^  (\d+)\. (.+)$/gm)].filter(([, , label]) => label.startsWith(step.choose));
            assert.equal(options.length, 1, `No unique choice ${step.choose} in ${menu}`);
            textAt = index + prompt.length;
            return options[0][1] + '\n';
          }, `login choice ${step.choose}`);
          input.push(choice);
          child.stdin.write(choice);
        } else if (step.input !== undefined) {
          input.push(step.input);
          child.stdin.write(step.input);
        } else if (step.end) child.stdin.end();
        else throw Error(`Unknown scenario step: ${JSON.stringify(step)}`);
      }
      if (scenario.login !== 'tty') child.stdin.end();
    },
    save() {
      artifacts['stderr.txt'] = stderr;
      if (scenario.login) {
        artifacts['terminal.stdout'] = stdout + decoder.end();
        artifacts['terminal-input.jsonl'] = jsonl(input);
      } else {
        artifacts['exchange.jsonl'] = exchange.join('');
        pending += decoder.end();
        if (pending) throw Error(`Unterminated ACP output: ${JSON.stringify(pending)}`);
      }
      if (invalid) throw invalid;
    },
  };
}

export async function capture(scenario, client, daemon, abort, inspect = () => {}) {
  const { env, sandbox, dispose } = reserve(scenario, daemon);
  const artifacts = {}, requests = [], owners = new Set();
  const startedAt = Date.now();
  let launched = false, model, proxy, childRun, error, io, closed, port;
  const supervisor = createServer(socket => {
    launched = true;
    owners.add(socket);
    socket.on('error', () => {});
    socket.once('close', () => owners.delete(socket));
  });
  const killClient = () => {
    const pid = childRun?.child.pid;
    if (!closed && pid && childRun.child.exitCode === null && childRun.child.signalCode === null) {
      try { process.kill(-pid, scenario.login === 'tty' ? 'SIGTERM' : 'SIGKILL'); }
      catch (error) { if (error.code !== 'ESRCH') childRun.child.kill('SIGKILL'); }
    }
  };
  function failed(cause) { error ??= cause; }
  try {
    supervisor.listen(paths.supervisor);
    await once(supervisor, 'listening');
    model = await provider({ agent: paths.agent }, scenario.provider ?? [], requests, 'm1', [], scenario.model);
    if (scenario.thoughts) proxy = await thoughtProxy(paths.agent);
    const { providers } = JSON.parse(readFileSync(join(paths.agent, 'models.json'), 'utf8'));
    port = proxy?.port ?? Number(new URL(Object.values(providers)[0].baseUrl).port);
    sandbox(port);
    abort.throwIfAborted();
    childRun = start(scenario, env, client);
    childRun.done.then(() => { closed = true; }, () => {});
    io = drive(scenario, childRun.child, model, artifacts, abort);
    await io.run();
    const [code, signalName] = await until(childRun.done, AbortSignal.any([timeout(), abort]));
    artifacts['exit.json'] = JSON.stringify({ code, signal: signalName }) + '\n';
    model.verify();
  } catch (cause) {
    failed(cause);
    killClient();
    if (childRun) {
      const result = await childRun.done.catch(() => null);
      if (result) artifacts['exit.json'] = JSON.stringify({ code: result[0], signal: result[1] }) + '\n';
    }
  } finally {
    try { io?.save(); } catch (cause) { failed(cause); }
    proxy?.close();
    model?.close();
    const stopped = new Promise((resolve) => supervisor.close(resolve));
    const sockets = [...owners];
    for (const owner of sockets) owner.write('stop');
    const signal = timeout();
    try {
      await Promise.all(sockets.map(socket => once(socket, 'close', { signal })));
      await stopped;
    } catch (cause) {
      for (const owner of sockets) owner.destroy();
      throw Error(`Daemon did not exit. Retained fixture at ${paths.rt}.`, { cause });
    }
    try {
      const connections = new Map();
      artifacts['daemon-frames.jsonl'] = daemon === 'ts' ? missing(paths.frames) : readTap(paths.wire)
        .replace(/^\{"connection":"([0-9]+:[0-9]+)"/gm, (_, id) => {
          if (!connections.has(id)) connections.set(id, `cli${connections.size + 1}`);
          return `{"connection":"${connections.get(id)}"`;
        });
      artifacts['provider-requests.jsonl'] = jsonl(requests);
      if (launched && !artifacts['daemon-frames.jsonl']) {
        failed(Error('The daemon started but no client frames were captured.'));
      }
      const diagnostics = missing(paths.log) + missing(join(paths.rt, 'runtime/stderr.log'));
      inspect(env, diagnostics);
      if (error && diagnostics) error.message += '\nDaemon launch diagnostics:\n' + diagnostics;
      if (error && artifacts['stderr.txt']) error.message += '\nClient stderr:\n' + artifacts['stderr.txt'];
      if (error && artifacts['terminal.stdout']) error.message += '\nClient terminal:\n' + artifacts['terminal.stdout'];
    } finally { dispose(); }
  }
  return { artifacts, error, meta: { port, startedAt, endedAt: Date.now() } };
}
