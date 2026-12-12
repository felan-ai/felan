import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { closeSync, copyFileSync, existsSync, openSync, readFileSync, writeFileSync } from 'node:fs';
import { loadavg } from 'node:os';
import { join } from 'node:path';
import { setMaxListeners } from 'node:events';
import { parseArgs } from 'node:util';
import { provider } from '../session-compare/provider.mjs';
import { launch, openClient } from './daemon.mjs';
import { bounded, cleanup, isolate } from './isolation.mjs';
import { create } from './workloads.mjs';

let slots = Array.from({ length: 32 }, (_, i) => i);
const parentModel = (i) => `parent-${i}`, childModel = (i) => `child-${i}`;
const key = (round, slot) => `${round}-${slot}`;
const firstText = (tag) => `Started the child for ${tag}.`;
const childText = (tag) => `The note is about a violet bicycle, ${tag}.`;
const finalText = (tag) => `Recorded the child's answer for ${tag}.`;
const replies = (startRound, rounds) => Array.from({ length: rounds }, (_, offset) => slots.flatMap((slot) => {
  const tag = key(startRound + offset, slot), parent = parentModel(slot), child = childModel(slot);
  return [
    { model: parent, parts: [{ tool: 'Agent', id: `agent_${tag}`, args: {
      prompt: `Read the note for ${tag}.`, description: `Read the note ${tag}`, subagent_type: 'general', model: `m1/${child}`,
    } }], finish: 'tool_calls' },
    { model: parent, parts: [{ text: firstText(tag) }] },
    { model: child, startAfter: `child-${tag}`, parts: [{ tool: 'read', id: `read_${tag}`, args: { path: 'fixture.txt' } }], finish: 'tool_calls' },
    { model: child, parts: [{ text: childText(tag) }] },
    { model: parent, parts: [{ text: finalText(tag) }] },
  ];
})).flat();
const text = (message) => message.content.filter((part) => part.type === 'text').map((part) => part.text).join('');
const messageFrame = (session, expected) => (frame) => frame.session === session &&
  frame.change?.type === 'message.completed' && frame.change.message.role === 'assistant' && text(frame.change.message) === expected;
const idleFrame = (session) => (frame) => frame.session === session && frame.change?.type === 'run.updated' &&
  frame.change.run.id && frame.change.run.state === 'idle';

function watch(client) {
  const frames = [], waiters = new Set();
  let failure;
  const end = client.onFrame({
    reject(error) {
      failure = error;
      for (const waiter of waiters) waiter.reject(error);
    },
    frame(frame) {
      const index = frames.push(frame) - 1;
      for (const waiter of waiters) {
        if (index >= waiter.start && waiter.predicate(frame)) waiter.resolve(frame);
      }
    },
  });
  return { frames, end, async wait(predicate, start = 0) {
    if (failure) throw failure;
    const found = frames.slice(start).find(predicate);
    if (found) return found;
    const waiter = { ...Promise.withResolvers(), predicate, start };
    waiters.add(waiter);
    try {
      return await waiter.promise;
    } finally {
      waiters.delete(waiter);
    }
  } };
}

export function checkAttachment(snapshot, frames) {
  const issues = [], kinds = [], seen = new Set([snapshot.revision]);
  let previous = snapshot.revision, revisions = 0, textFrames = 0, lastStream;
  for (const frame of frames) {
    if (frame.session !== snapshot.session) continue;
    if (frame.stream) {
      const { id, kind } = frame.stream, label = `text.${kind}`;
      if (lastStream !== id || kinds.at(-1) !== label) kinds.push(label);
      lastStream = id;
      textFrames++;
      continue;
    }
    lastStream = undefined;
    const kind = frame.change?.type ?? (frame.presentationEvent ? 'presentationEvent' : 'unknown');
    kinds.push(kind);
    if (!frame.change && frame.rev === undefined) continue;
    const current = { position: kinds.length - 1, kind, previous, revision: frame.rev ?? null };
    if (!Number.isSafeInteger(frame.rev)) issues.push(['invalid revision', current]);
    else {
      if (seen.has(frame.rev)) issues.push(['repeated revision', current]);
      if (frame.rev < previous) issues.push(['backward revision', current]);
      if (frame.rev > previous + 1) issues.push(['revision gap', current]);
      seen.add(frame.rev);
      previous = frame.rev;
    }
    revisions++;
  }
  return { snapshotRevision: snapshot.revision, revisions, textFrames, kinds, issues };
}

function checkMessages(frames, session, expectedTexts) {
  let toolResults = 0;
  const streams = new Map(), messages = new Map(), issues = [];
  for (const frame of frames.filter((frame) => frame.session === session)) {
    if (frame.stream?.kind === 'assistant') {
      const key = frame.stream.message;
      const partial = streams.get(key) ?? '';
      if (frame.stream.offset !== Array.from(partial).length) issues.push(['text gap or overlap', frame.stream.offset]);
      streams.set(key, partial + frame.text);
    } else if (frame.change?.type === 'message.completed') {
      const message = frame.change.message, id = message.entryId ?? message.id;
      if (messages.has(id)) issues.push(['duplicate completion', message.role]);
      messages.set(id, message);
      if (message.role === 'tool') {
        for (const part of message.content.filter((part) => part.type === 'tool_result')) {
          if (part.isError) issues.push(['failed tool']);
          toolResults++;
        }
      }
    }
  }
  const expected = [...messages.values()].filter((m) => m.role === 'assistant').map(text).filter(Boolean);
  if (JSON.stringify(expected) !== JSON.stringify(expectedTexts)) issues.push(['unexpected completed texts', expected]);
  if (streams.size !== expectedTexts.length) issues.push(['unexpected stream count', streams.size]);
  const completedText = new Map([...messages.values()].filter((m) => m.role === 'assistant' && text(m)).map((m) => [m.id, text(m)]));
  for (const [id, received] of streams) {
    if (received !== completedText.get(id)) issues.push(['stream differs from completion']);
  }
  if (toolResults !== 1) issues.push(['unexpected tool result count', toolResults]);
  return { toolResults, messages, issues };
}

function history(page, fixture, parent, child) {
  const ids = new Map();
  const ordinal = (id) => {
    if (!ids.has(id)) ids.set(id, ids.size + 1);
    return `<id:${ids.get(id)}>`;
  };
  function normalize(value, key) {
    if (Array.isArray(value)) return value.map((item) => normalize(item));
    if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, normalize(v, k)]));
    if (['timestamp', 'createdAt', 'startedAt', 'updatedAt', 'finishedAt', 'settledAt', 'completedAt', 'closedAt'].includes(key) &&
      (typeof value === 'number' || typeof value === 'string')) return '<time>';
    if (typeof value !== 'string') return value;
    if (['branch', 'entryId', 'id', 'parentId', 'parentEntryId'].includes(key) && /^[a-f0-9]{8}$/i.test(value)) return ordinal(value);
    return value.replaceAll(fixture.root, '<fixture>').replaceAll(parent, '<root>').replaceAll(child, '<child>')
      .replace(/\b[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}\b/gi, ordinal);
  }
  assert.equal(page.cursor, undefined, 'Expected the entire fixture history in the attach snapshot');
  return normalize(page);
}

function validateHistory(snapshot, initial, wire) {
  const idOf = (entry) => entry.entryId ?? entry.id;
  const seen = new Map(initial.history.entries.map((entry) => [idOf(entry), entry]));
  for (const [id, message] of wire.messages) {
    if (seen.has(id)) wire.issues.push(['snapshot message repeated on wire', message.role]);
    seen.set(id, message);
  }
  const ids = new Set(snapshot.history.entries.map(idOf));
  for (const [id, message] of seen) {
    if (['user', 'assistant', 'tool'].includes(message.role) && !ids.has(id)) {
      wire.issues.push(['live message missing after reopening', message.role]);
    }
  }
  for (const message of snapshot.history.entries) {
    if (['user', 'assistant', 'tool'].includes(message.role) && !seen.has(idOf(message))) {
      wire.issues.push(['reopened message missing on wire', message.role]);
    }
  }
  const { messages, ...counts } = wire;
  return counts;
}

async function runRoot(fixture, fake, daemon, round, slot, state, signal) {
  const tag = key(round, slot);
  let client, wire, reopened, reopenedWire;
  try {
    client = await openClient(fixture, daemon.identity, signal);
    wire = watch(client);
    state[slot] = 'create';
    const { result: { sessionId: parent } } = await create(fixture, client, parentModel(slot));
    const attach = (c, session) => c.request('attach', { expected: daemon.identity }, session);
    const { result: { snapshot: parentInitial } } = await attach(client, parent);
    state[slot] = 'prompt';
    await client.request('prompt', { text: `Start a child to read a note, ${tag}.` }, parent);
    await wire.wait(messageFrame(parent, firstText(tag)));
    const firstIdle = wire.frames.indexOf(await wire.wait(idleFrame(parent)));
    state[slot] = 'child';
    const { result: { items } } = await client.request('executions.list', {}, parent);
    assert.equal(items.length, 1);
    const { id: child } = items[0];
    const { result: { snapshot: childInitial } } = await attach(client, child);
    const next = wire.frames.length;
    fake.release(`child-${tag}`);
    await wire.wait(messageFrame(child, childText(tag)), next);
    await wire.wait(messageFrame(parent, finalText(tag)), next);
    await wire.wait(idleFrame(parent), firstIdle + 1);
    const { result: finished } = await client.request('executions.read', { executionId: child }, parent);
    assert.equal(finished.state, 'completed');
    assert.equal(finished.result.text, childText(tag));
    state[slot] = 'close';
    await client.request('close', {}, parent);
    wire.end();
    client.close();
    state[slot] = 'reopen';
    reopened = await openClient(fixture, daemon.identity, signal);
    reopenedWire = watch(reopened);
    const { result: { snapshot: parentSnapshot } } = await attach(reopened, parent);
    const { result: { snapshot: childSnapshot } } = await attach(reopened, child);
    state[slot] = 'delete';
    await reopened.request('session.delete', {}, parent);
    for (const id of [parent, child]) await assert.rejects(attach(reopened, id), /not_found/);
    const summarize = (initial, snapshot, expected) => ({
      history: history(snapshot.history, fixture, parent, child),
      attachments: [checkAttachment(initial, wire.frames), checkAttachment(snapshot, reopenedWire.frames)],
      ...validateHistory(snapshot, initial, checkMessages(wire.frames, snapshot.session, expected)),
    });
    const result = {
      root: summarize(parentInitial, parentSnapshot, [firstText(tag), finalText(tag)]),
      child: summarize(childInitial, childSnapshot, [childText(tag)]),
    };
    state[slot] = 'done';
    return result;
  } catch (error) {
    throw new Error(`Root ${tag} at ${state[slot]}: ${error.message}`, { cause: error });
  } finally {
    wire?.end();
    reopenedWire?.end();
    reopened?.close();
    client?.close();
  }
}

function firstDifference(expected, actual, path = []) {
  if (expected === actual) return;
  if (expected && actual && typeof expected === 'object' && typeof actual === 'object' && Array.isArray(expected) === Array.isArray(actual)) {
    const left = Object.keys(expected), right = Object.keys(actual);
    for (let index = 0; index < Math.max(left.length, right.length); index++) {
      const key = left[index];
      if (key !== right[index]) {
        if (Array.isArray(expected)) return { path: [...path, index], expected: expected[index], actual: actual[index] };
        return { path: [...path, { keyPosition: index }], expected: key, actual: right[index] };
      }
      const difference = firstDifference(expected[key], actual[key], [...path, Array.isArray(expected) ? index : key]);
      if (difference) return difference;
    }
    return;
  }
  return { path, expected, actual };
}

export function compareRounds(references, actual) {
  const expected = new Map(), differences = [], missingRounds = [];
  let histories = 0, attachments = 0;
  for (const reference of references) for (const { round, roots } of reference.rounds) {
    if (!roots) continue;
    assert(!expected.has(round), `Duplicate reference round ${round}`);
    expected.set(round, roots);
  }
  for (const { round, roots } of actual.rounds) {
    if (!roots) continue;
    const reference = expected.get(round);
    if (!reference) { missingRounds.push(round); continue; }
    assert.equal(reference.length, roots.length, `Root count in round ${round}`);
    for (let root = 0; root < roots.length; root++) for (const session of ['root', 'child']) {
      const left = reference[root][session], right = roots[root][session];
      const record = (check, difference) => {
        if (difference) differences.push({ round, root, session, check, ...difference });
      };
      histories++;
      record('history', firstDifference(left.history, right.history));
      for (const [index, attachment] of ['initial', 'reopened'].entries()) {
        attachments++;
        record(attachment, firstDifference(left.attachments[index].kinds, right.attachments[index].kinds));
      }
    }
  }
  return { histories, attachments, missingRounds, differences };
}

function timeoutOption(value, fallback) {
  const ms = Number(value ?? fallback);
  assert(Number.isSafeInteger(ms) && ms > 0 && ms <= 2_147_483_647, 'Expected a positive timeout in milliseconds');
  return ms;
}

async function main() {
  const { values } = parseArgs({ options: {
    typescript: { type: 'boolean' }, rust: { type: 'string' }, threads: { type: 'string' }, out: { type: 'string' },
    rounds: { type: 'string' }, 'start-round': { type: 'string' }, reference: { type: 'string', multiple: true },
    'round-timeout-ms': { type: 'string' }, 'run-timeout-ms': { type: 'string' }, roots: { type: 'string' },
  } });
  const { rust, out, reference = [] } = values;
  const startRound = Number(values['start-round'] ?? 0), rounds = Number(values.rounds ?? 20 - startRound);
  const threads = values.typescript ? null : Number(values.threads);
  assert(out?.startsWith('/'), 'Pass an absolute --out path');
  assert(values.typescript ? !rust && values.threads === undefined : rust?.startsWith('/') && [1, 8].includes(threads),
    'Pass --typescript or an absolute --rust path and --threads 1 or 8');
  assert(Number.isInteger(startRound) && startRound >= 0 && Number.isInteger(rounds) && rounds >= 1 && startRound + rounds <= 20,
    'Expected 1 to 20 rounds within the range starting at 0');
  const rootCount = Number(values.roots ?? slots.length);
  assert(Number.isInteger(rootCount) && rootCount >= 1 && rootCount <= slots.length, 'Expected 1 to 32 roots');
  slots = slots.slice(0, rootCount);
  assert.equal(process.platform, 'darwin');
  assert.equal(process.versions.node, '22.23.4');
  const roundMs = timeoutOption(values['round-timeout-ms'], 25_000), runMs = timeoutOption(values['run-timeout-ms'], 150_000);
  const references = reference.map((path) => JSON.parse(readFileSync(path, 'utf8')));
  const build = values.typescript ? 'typescript' : `rust-${threads}`;
  const report = { build, threads, rootCount: slots.length, startRound, requestedRounds: rounds, roundMs, runMs, rounds: [], failure: null };
  const output = openSync(out, 'wx', 0o600);
  const ctl = new AbortController(), { signal } = ctl;
  setMaxListeners(0, signal);
  const stop = (name) => ctl.abort(new Error(name));
  const timer = setTimeout(stop, runMs, `Run budget expired after ${runMs} ms`);
  process.on('SIGINT', stop);
  process.on('SIGTERM', stop);
  let fixture, daemon, fake, nextRound = startRound;
  try {
    fixture = isolate('m1');
    report.fixtureRoot = fixture.root;
    console.log(`${build} fixture ${fixture.root}`);
    if (threads) fixture.env.FELAN_DAEMON_THREADS = String(threads);
    const host = JSON.parse(readFileSync(fixture.hostConfig, 'utf8'));
    host.extensions.push({ package: '@felan-ai/ext-subagents' });
    writeFileSync(fixture.hostConfig, JSON.stringify(host));
    fake = await provider(fixture, replies(startRound, rounds), [], 'm1', [], {
      extraModels: slots.flatMap((slot) => [{ id: parentModel(slot) }, { id: childModel(slot) }]),
      settings: { builtinExtensions: { powerline: false, memory: false, sessionTitle: false }, compaction: { enabled: false } },
    });
    const port = Number(new URL(JSON.parse(readFileSync(join(fixture.agent, 'models.json'), 'utf8')).providers.m1.baseUrl).port);
    daemon = await launch(fixture, rust, port, signal);
    for (let round = startRound; round < startRound + rounds; round++) {
      signal.throwIfAborted();
      const load = loadavg(), start = performance.now(), states = slots.map(() => 'connect');
      try {
        const roots = await bounded(Promise.all(slots.map((slot) => runRoot(fixture, fake, daemon, round, slot, states, signal))),
          roundMs, `Round ${round}`);
        const elapsedMs = performance.now() - start;
        report.rounds.push({ round, load, elapsedMs, roots });
        nextRound++;
        console.log(`${build} round ${round}: ${roots.length} roots, ${elapsedMs.toFixed(0)} ms, load ${load[0].toFixed(2)}`);
      } catch (error) {
        const evidence = { round, load, elapsedMs: performance.now() - start, states: [...states] };
        report.rounds.push(evidence);
        if (!signal.aborted) {
          evidence.failure = error.message;
          if (/timed out/.test(error.message)) {
            try {
              evidence.sample = `${out}.sample.txt`;
              execFileSync('/usr/bin/sample', [String(daemon.checkedPid()), '1', '1', '-file', evidence.sample], { timeout: 8000 });
            } catch (sampleError) {
              evidence.sampleError = sampleError.message;
            }
          }
        }
        throw error;
      }
    }
    fake.verify();
    daemon.client.close();
    await daemon.stop();
  } catch (error) {
    if (signal.aborted && !report.rounds.at(-1)?.failure) report.interruption = signal.reason.message;
    else report.failure = error.message;
    report.resumeAt = nextRound;
    console.error(report.interruption ?? error);
    process.exitCode = 1;
  } finally {
    clearTimeout(timer);
    ctl.abort(new Error('Stress run ended'));
    fake?.close();
    try {
      if (daemon) {
        const diagnostics = daemon.diagnostics();
        report.panicLines = diagnostics.split('\n').filter((line) => /panicked at|fatal runtime error/i.test(line));
        if (report.failure || report.interruption) {
          report.diagnostics = diagnostics;
          const log = join(fixture.directory, 'runtime/stderr.log');
          if (existsSync(log)) copyFileSync(log, `${out}.daemon.log`);
        }
      }
    } finally {
      try {
        if (fixture) await cleanup(fixture);
      } catch (error) {
        report.cleanupError = error.message;
        process.exitCode = 1;
      } finally {
        process.off('SIGINT', stop);
        process.off('SIGTERM', stop);
        try {
          report.frameIssues = report.rounds.flatMap(({ roots }) => roots ?? []).reduce((total, { root, child }) =>
            total + [root, child].flatMap(({ issues, attachments }) => [issues, ...attachments.map((item) => item.issues)]).flat().length, 0);
          if (report.frameIssues || report.panicLines?.length) process.exitCode = 1;
          if (references.length) {
            report.comparison = compareRounds(references, report);
            if (report.comparison.differences.length || report.comparison.missingRounds.length) process.exitCode = 1;
          }
        } finally {
          writeFileSync(output, JSON.stringify(report) + '\n');
          closeSync(output);
        }
      }
    }
  }
}

if (import.meta.main) await main();
