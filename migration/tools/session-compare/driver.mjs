import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { EventEmitter, once } from 'node:events';
import { lstatSync, readFileSync, unlinkSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as sleep } from 'node:timers/promises';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { connectLocalIpc } from '../../../original/apps/daemon/dist/daemon/ipc.js';
import { protocolTarget } from '../../../original/apps/daemon/dist/daemon/target.js';
import { check, daemon, jsonClient, skillFixturePath, stop } from './isolation.mjs';
import { makeMemoryDue, memoryDirectory, memoryWriterOwner, retainedMemoryManifest } from './memory-fixture.mjs';
import { followMcpAuthorization } from './mcp-fixture.mjs';

function uuid7() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = 0x70 | bytes[6] & 15;
  bytes[8] = 0x80 | bytes[8] & 63;
  const s = bytes.toString('hex');
  return `${s.slice(0, 8)}-${s.slice(8, 12)}-${s.slice(12, 16)}-${s.slice(16, 20)}-${s.slice(20)}`;
}
function path(o, p) {
  return p.split('.').reduce((v, k) => v?.[k], o);
}
function fill(v, vars) {
  if (typeof v === 'string' && v.startsWith('$')) {
    const result = path(vars, v.slice(1));
    assert.notEqual(result, undefined, `Missing ${v}`);
    return result;
  }
  if (v && typeof v === 'object') {
    return Array.isArray(v)
      ? v.map((x) => fill(x, vars))
      : Object.fromEntries(Object.entries(v).map(([k, x]) => [k, fill(x, vars)]));
  }
  return v;
}
async function connection(i, id, art) {
  check(i);
  const socket = await connectLocalIpc(i.resolved), frames = [], signal = new EventEmitter();
  let pending = '', mark = 0, error, sample;
  socket.setEncoding('utf8');
  socket.on('error', (e) => {
    error = e;
    signal.emit('change');
  });
  socket.on('close', () => signal.emit('change'));
  socket.on('data', (s) => {
    pending += s;
    let n;
    while ((n = pending.indexOf('\n')) !== -1) {
      const line = pending.slice(0, n);
      pending = pending.slice(n + 1);
      try {
        const frame = JSON.parse(line);
        if (sample && sample.frame.id === frame.re) {
          const { frame: request, pendingState } = sample;
          sample = undefined;
          if (frame.outcome === 'accepted' && frame.result?.state === pendingState) {
            frames.push(frame);
            continue;
          }
          art.client.push(JSON.stringify({ connection: id, frame: request }));
        }
        art.server.push(`{"connection":${JSON.stringify(id)},"frame":${line}}`);
        frames.push(frame);
      } catch (e) {
        error = e;
      }
    }
    signal.emit('change');
  });
  return {
    socket,
    send(frame, pendingState) {
      assert(!sample, 'Previous setup read has not returned');
      mark = frames.length;
      if (pendingState !== undefined) sample = { frame, pendingState };
      else art.client.push(JSON.stringify({ connection: id, frame }));
      socket.write(JSON.stringify(frame) + '\n');
    },
    async wait(match) {
      const clock = AbortSignal.timeout(20000);
      try {
        for (;;) {
          if (error) throw error;
          const f = frames.slice(mark).find((frame) => Object.entries(match).every(([p, v]) => path(frame, p) === v));
          if (f) return f;
          if (socket.destroyed) throw Error('Connection closed');
          await once(signal, 'change', { signal: clock });
        }
      } catch (e) {
        throw Error(
          `Waiting for ${JSON.stringify(match)} on ${id}: ${e.message}. Last frame: ${
            JSON.stringify(frames.at(-1) ?? null).slice(-2400)
          }`,
        );
      }
    },
    revision() {
      return frames.findLast((f) => f.rev)?.rev;
    },
    branch() {
      return frames.findLast((f) => f.change?.type === 'branch.updated')?.change.branch;
    },
  };
}
export async function drive(i, cmd, scenario, art, provider, platform) {
  const vars = {
    platform: platform && { origin: platform.origin, hostId: platform.hostId },
    ...scenario.variablesByHost?.[i.hostName],
    cwd: i.work, version: FELAN_VERSION, target: protocolTarget(i.resolved), exportPath: i.exportPath,
  };
  const clients = new Map();
  let d, failure;
  try {
    d = await daemon(i, cmd);
    vars.identity = d.identity;
    for (const step of scenario.steps) {
      const id = step.on ?? 'a';
      let c = clients.get(id);
      if (step.cli) {
        const p = jsonClient(i, step.cli);
        let output = '';
        p.stdout.setEncoding('utf8').on('data', (s) => output += s);
        const result = await Promise.race([p.done, sleep(30000, undefined, { ref: false })]);
        assert.equal(result?.code, 0, `CLI failed: ${p.stderrText}`);
        for (const side of ['client', 'server']) {
          art[side].push(...readFileSync(join(i.root, side + '.jsonl'), 'utf8').trimEnd().split('\n'));
        }
        assert(art.client.some((e) => JSON.parse(e).frame.op === 'prompt'));
        art.output = output;
        continue;
      }
      if (step.disconnect) {
        assert(c, `No connection ${id} to disconnect`);
        c.socket.destroy();
        clients.delete(id);
        continue;
      }
      if (step.waitForSessionSetup) {
        assert(Number.isInteger(step.waitForSessionSetup) && step.waitForSessionSetup > 0 && step.waitForSessionSetup <= 5000);
        await sleep(step.waitForSessionSetup);
        continue;
      }
      if (step.waitForSetupWorker) {
        assert(Number.isInteger(step.waitForSetupWorker) && step.waitForSetupWorker > 0 && step.waitForSetupWorker <= 5000);
        await sleep(step.waitForSetupWorker);
        continue;
      }
      if (step.waitForStop) {
        const exit = await Promise.race([d.child.done, sleep(5000, undefined, { ref: false })]);
        assert.equal(exit?.code, 0, `Management request did not stop the daemon: ${JSON.stringify(exit)}`);
        continue;
      }
      if (step.waitForEviction) {
        check(i);
        const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly: true });
        try {
          const query = db.prepare('SELECT data FROM sessions WHERE id = ?');
          const deadline = performance.now() + 90000;
          while (JSON.parse(query.get(fill(step.waitForEviction, vars)).data).residency !== 'evicted') {
            assert(performance.now() < deadline, 'Session was not evicted');
            await sleep(250);
          }
        } finally { db.close(); }
        continue;
      }
      if (step.removeSkill) {
        const { scope, name } = step.removeSkill;
        unlinkSync(skillFixturePath(i, scope, name));
        continue;
      }
      if (step.remoteCommand) {
        assert(platform);
        platform.invoke(fill(step.remoteCommand, vars));
        continue;
      }
      if (step.remotePrompt) {
        assert(platform);
        platform.prompt(fill(step.remotePrompt, vars));
        continue;
      }
      if (step.waitForPlatform) {
        assert(platform);
        await platform.wait(fill(step.waitForPlatform, vars));
        continue;
      }
      if (step.waitForRequests) {
        await provider.waitForRequests(step.waitForRequests);
        continue;
      }
      if (step.disconnectProvider) {
        await provider.disconnect(step.disconnectProvider);
        continue;
      }
      if (step.waitForWorkspaceFile) {
        check(i);
        assert(/^[a-z0-9][a-z0-9._-]*$/i.test(step.waitForWorkspaceFile), 'Invalid workspace fixture file name');
        const deadline = performance.now() + 10000;
        const file = join(i.work, step.waitForWorkspaceFile);
        while (!lstatSync(file, { throwIfNoEntry: false })?.isFile()) {
          assert(performance.now() < deadline, `Workspace fixture did not write ${step.waitForWorkspaceFile}`);
          await sleep(20);
        }
        continue;
      }
      if (step.waitForMessages) {
        check(i);
        const { session, count } = fill(step.waitForMessages, vars);
        const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly: true });
        try {
          const query = db.prepare(`SELECT count(*) AS count FROM projections
            WHERE json_extract(id, '$[0]') = ? AND json_extract(data, '$.value.type') = 'message'`);
          const deadline = performance.now() + 20000;
          while (query.get(session).count < count) {
            assert(performance.now() < deadline, `Session ${session} did not project ${count} messages`);
            await sleep(20);
          }
        } finally { db.close(); }
        continue;
      }
      if (step.waitExecution) {
        check(i);
        const { id, state } = fill(step.waitExecution, vars);
        const db = new DatabaseSync(join(i.agent, 'daemon-control/control.sqlite'), { readOnly: true });
        try {
          const query = db.prepare('SELECT data FROM sessions WHERE id = ?');
          const deadline = performance.now() + 20000;
          for (;;) {
            const row = query.get(id);
            const execution = row ? JSON.parse(row.data).execution : undefined;
            if ((execution?.outcome ?? (execution?.startedAt ? 'running' : execution ? 'queued' : undefined)) === state) break;
            assert(performance.now() < deadline, `Execution did not become ${state}`);
            await sleep(20);
          }
        } finally { db.close(); }
        continue;
      }
      if (step.waitForMemorySummary) {
        check(i);
        assert(scenario.memoryFixture);
        const summary = join(memoryDirectory(i.agent, i.work), 'current/summary.md');
        const deadline = performance.now() + 10000;
        while (!lstatSync(summary, { throwIfNoEntry: false })?.isFile() || readFileSync(summary, 'utf8') !== step.waitForMemorySummary) {
          assert(performance.now() < deadline, 'Memory worker did not publish the fixture summary');
          await sleep(20);
        }
        continue;
      }
      if (step.waitForMemoryRun) {
        check(i);
        assert(scenario.captureMemoryRun);
        const project = memoryDirectory(i.agent, i.work);
        const deadline = performance.now() + 10000;
        while (JSON.parse(retainedMemoryManifest(project) ?? 'null')?.status !== step.waitForMemoryRun) {
          assert(performance.now() < deadline, `Memory worker did not become ${step.waitForMemoryRun}`);
          await sleep(20);
        }
        continue;
      }
      if (step.waitForMemoryJournal) {
        check(i);
        assert(scenario.captureMemoryRun);
        const project = memoryDirectory(i.agent, i.work);
        const manifest = JSON.parse(retainedMemoryManifest(project));
        assert(/^[0-9Ta-fZ_-]+\.jsonl$/.test(manifest.sessionFile));
        const file = join(i.agent, 'sessions/memory', manifest.sessionFile);
        const deadline = performance.now() + 10000;
        for (;;) {
          const journal = readFileSync(file, 'utf8');
          const complete = journal.slice(0, journal.lastIndexOf('\n')).split('\n').map(JSON.parse);
          if (complete.some(entry => entry.message?.toolCallId === step.waitForMemoryJournal)) break;
          assert(performance.now() < deadline, 'Memory worker did not flush the tool result');
          await sleep(20);
        }
        continue;
      }
      if (step.restart) {
        assert([true, 'ts', 'crash'].includes(step.restart), 'Unknown daemon restart mode');
        for (const x of clients.values()) x.socket.destroy();
        clients.clear();
        if (step.restart === 'crash') {
          check(i);
          if (scenario.captureMemoryLocks) {
            art.memoryLockOwner = memoryWriterOwner(memoryDirectory(i.agent, i.work));
            assert.equal(JSON.parse(art.memoryLockOwner).pid, d.child.pid);
          }
          assert(d.child.kill('SIGKILL'));
          assert.equal((await d.child.done).signal, 'SIGKILL');
          d = undefined;
        } else await stop(d.child);
        if (step.makeMemoryDue) {
          check(i);
          assert(scenario.memoryFixture && scenario.legacyTranscripts?.includes(step.makeMemoryDue));
          await makeMemoryDue(i.agent, i.work, step.makeMemoryDue);
        }
        d = await daemon(i, step.restart === 'ts' ? undefined : cmd);
        vars.identity = d.identity;
        continue;
      }
      if (!c) {
        c = await connection(i, id, art);
        clients.set(id, c);
      }
      if (step.followMcpAuthorization) {
        assert(['oauth', 'oauth-denied'].includes(scenario.mcpFixture));
        await followMcpAuthorization(fill(step.followMcpAuthorization, vars), scenario.mcpFixture);
        continue;
      }
      if (step.release) {
        provider.release(step.release);
        continue;
      }
      if (step.releaseWorkspaceFile) {
        check(i);
        assert.match(step.releaseWorkspaceFile, /^[a-z0-9][a-z0-9-]*$/);
        writeFileSync(join(i.work, step.releaseWorkspaceFile), '', { flag: 'wx', mode: 0o600 });
        continue;
      }
      if (step.releaseClaudeSdk) {
        assert(scenario.claudeCode === true);
        check(i);
        writeFileSync(join(i.work, 'claude-sdk-release'), '', { flag: 'wx' });
        continue;
      }
      let frame;
      if (step.send || step.control) {
        vars.revision = c.revision();
        vars.branch = c.branch() ?? vars.branch;
        const payload = fill(step.send ?? step.control, vars);
        const pendingState = step.retrySetupWhile;
        if (pendingState !== undefined) {
          assert(payload.op === 'host.setup.read' && ['running', 'cancelling'].includes(pendingState) &&
            typeof step.expect?.['result.state'] === 'string' && step.expect['result.state'] !== pendingState);
        }
        const deadline = performance.now() + 20000;
        do {
          const request = { ...(step.control ? { control: 1 } : { v: 1 }), id: uuid7(), ...payload };
          c.send(request, pendingState);
          frame = await c.wait({ re: request.id });
          assert.equal(frame.outcome, step.reject ? 'rejected' : step.indeterminate ? 'indeterminate' : 'accepted', `${request.op}: ${JSON.stringify(frame.error)}`);
          if (step.reject) assert.equal(frame.error?.code, step.reject, request.op);
          if (pendingState === undefined || frame.result?.state !== pendingState) break;
          assert(performance.now() < deadline, `host.setup.read remained ${pendingState}`);
          await sleep(50);
        } while (true);
      } else frame = await c.wait(fill(step.wait, vars));
      for (const [p, v] of Object.entries(fill(step.expect ?? {}, vars))) {
        assert.deepEqual(path(frame, p), v, `${step.send?.op ?? 'frame'}: ${p}`);
      }
      for (const [k, p] of Object.entries(step.save ?? {})) {
        vars[k] = path(frame, p);
        assert.notEqual(vars[k], undefined, `No ${p}`);
      }
    }
  } catch (error) {
    failure = error;
    throw error;
  } finally {
    for (const c of clients.values()) c.socket.destroy();
    if (d) {
      try { await stop(d.child); }
      catch (error) { throw failure ? new AggregateError([failure, error], `${failure.message}\n${error.message}`) : error; }
    }
  }
}
