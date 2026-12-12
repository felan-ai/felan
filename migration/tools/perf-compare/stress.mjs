import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { loadavg } from 'node:os';
import { join } from 'node:path';
import { setMaxListeners } from 'node:events';
import { parseArgs } from 'node:util';
import { provider } from '../session-compare/provider.mjs';
import { launch, openClient } from './daemon.mjs';
import { bounded, cleanup, isolate } from './isolation.mjs';
import { create } from './workloads.mjs';

const roots = 32;
const { values } = parseArgs({ options: {
  rust: { type: 'string' }, threads: { type: 'string' }, out: { type: 'string' }, rounds: { type: 'string' }, 'start-round': { type: 'string' },
} });
const { rust, out } = values;
const rounds = Number(values.rounds ?? 20), startRound = Number(values['start-round'] ?? 0), threads = Number(values.threads);
assert(rust?.startsWith('/') && out?.startsWith('/'), 'Pass absolute --rust and --out paths');
assert([1, 8].includes(threads), 'Pass --threads 1 or 8');
assert(Number.isInteger(startRound) && startRound >= 0 && Number.isInteger(rounds) && rounds >= 1 && startRound + rounds <= 20,
  'Expected 1 to 20 rounds within the range starting at 0');
assert.equal(process.platform, 'darwin');
assert.equal(process.versions.node, '22.23.4');
const slots = Array.from({ length: roots }, (_, i) => i);
const parentModel = (i) => `parent-${i}`, childModel = (i) => `child-${i}`;
const key = (round, slot) => `${round}-${slot}`;
const firstText = (tag) => `Started the child for ${tag}.`;
const childText = (tag) => `The note is about a violet bicycle, ${tag}.`;
const finalText = (tag) => `Recorded the child's answer for ${tag}.`;
const scripts = Array.from({ length: rounds }, (_, offset) => slots.flatMap((slot) => {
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
const ctl = new AbortController();
setMaxListeners(0, ctl.signal);
for (const name of ['SIGINT', 'SIGTERM']) process.on(name, () => ctl.abort(new Error(name)));
const report = { threads, roots, startRound, rounds: [], failure: null };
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

function checkFrames(frames, session, expectedTexts) {
  let previous, revisions = 0, textFrames = 0, toolResults = 0;
  const streams = new Map(), messages = new Map(), seenRevisions = new Set(), issues = [];
  for (const frame of frames.filter((frame) => frame.session === session)) {
    if (Number.isInteger(frame.rev)) {
      const current = [frame.rev, frame.change?.type];
      if (seenRevisions.has(frame.rev)) issues.push(['repeated revision', current]);
      if (previous && frame.rev < previous[0]) issues.push(['backward revision', previous, current]);
      seenRevisions.add(frame.rev);
      previous = current;
      revisions++;
    }
    if (frame.stream?.kind === 'assistant') {
      const key = frame.stream.message;
      const partial = streams.get(key) ?? '';
      if (frame.stream.offset !== Array.from(partial).length) issues.push(['text gap or overlap', frame.stream.offset]);
      streams.set(key, partial + frame.text);
      textFrames++;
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
  return { revisions, textFrames, toolResults, messages, issues };
}

function history(value, fixture, parent, child) {
  const ids = new Map();
  const ordinal = (id) => {
    if (!ids.has(id)) ids.set(id, ids.size + 1);
    return `<id:${ids.get(id)}>`;
  };
  function normalize(value, key) {
    if (Array.isArray(value)) return value.map((item) => normalize(item));
    if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value)
      .sort(([a], [b]) => a.localeCompare(b)).map(([k, v]) => [k, normalize(v, k)]));
    if (['timestamp', 'createdAt', 'startedAt', 'updatedAt', 'finishedAt', 'settledAt', 'completedAt', 'closedAt'].includes(key) &&
      (typeof value === 'number' || typeof value === 'string')) return '<time>';
    if (typeof value !== 'string') return value;
    if (['entryId', 'id', 'parentId', 'parentEntryId'].includes(key) && /^[a-f0-9]{8}$/i.test(value)) return ordinal(value);
    return value.replaceAll(fixture.root, '<fixture>').replaceAll(parent, '<root>').replaceAll(child, '<child>')
      .replace(/\b[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}\b/gi, ordinal);
  }
  return normalize(value.entries);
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

async function runRoot(fixture, fake, daemon, round, slot, state) {
  const tag = key(round, slot), signal = ctl.signal;
  const client = await openClient(fixture, daemon.identity, signal);
  const wire = watch(client);
  let reopened;
  try {
    state[slot] = 'create';
    const { result: { sessionId: parent } } = await create(fixture, client, parentModel(slot));
    const attach = (c, session) => c.request('attach', { expected: daemon.identity }, session);
    const { result: { snapshot: parentInitial } } = await attach(client, parent);
    state[slot] = 'prompt';
    await client.request('prompt', { text: `Start a child to read a note, ${tag}.` }, parent);
    await wire.wait(messageFrame(parent, firstText(tag)));
    await wire.wait(idleFrame(parent));
    state[slot] = 'child';
    const { result: { items } } = await client.request('executions.list', {}, parent);
    assert.equal(items.length, 1);
    const { id: child } = items[0];
    const { result: { snapshot: childInitial } } = await attach(client, child);
    const next = wire.frames.length;
    fake.release(`child-${tag}`);
    await wire.wait(messageFrame(child, childText(tag)), next);
    await wire.wait(messageFrame(parent, finalText(tag)), next);
    await wire.wait(idleFrame(parent), next);
    const { result: finished } = await client.request('executions.read', { executionId: child }, parent);
    assert.equal(finished.state, 'completed');
    assert.equal(finished.result.text, childText(tag));
    state[slot] = 'close';
    await client.request('close', {}, parent);
    wire.end();
    client.close();
    state[slot] = 'reopen';
    reopened = await openClient(fixture, daemon.identity, signal);
    const { result: { snapshot: parentSnapshot } } = await attach(reopened, parent);
    const { result: { snapshot: childSnapshot } } = await attach(reopened, child);
    const parentWire = checkFrames(wire.frames, parent, [firstText(tag), finalText(tag)]);
    const childWire = checkFrames(wire.frames, child, [childText(tag)]);
    const counts = { parent: validateHistory(parentSnapshot, parentInitial, parentWire), child: validateHistory(childSnapshot, childInitial, childWire) };
    state[slot] = 'delete';
    await reopened.request('session.delete', {}, parent);
    for (const id of [parent, child]) await assert.rejects(attach(reopened, id), /not_found/);
    state[slot] = 'done';
    return { counts, parent: history(parentSnapshot.history, fixture, parent, child), child: history(childSnapshot.history, fixture, parent, child) };
  } catch (error) {
    throw new Error(`Root ${tag} at ${state[slot]}: ${error.message}`, { cause: error });
  } finally {
    wire.end();
    reopened?.close();
    client.close();
  }
}

const fixture = isolate('m1');
let daemon, fake;
try {
  fixture.env.FELAN_DAEMON_THREADS = String(threads);
  const host = JSON.parse(readFileSync(fixture.hostConfig, 'utf8'));
  host.extensions.push({ package: '@felan-ai/ext-subagents' });
  writeFileSync(fixture.hostConfig, JSON.stringify(host));
  fake = await provider(fixture, scripts, [], 'm1', [], {
    extraModels: slots.flatMap((slot) => [{ id: parentModel(slot) }, { id: childModel(slot) }]),
    settings: { builtinExtensions: { powerline: false, memory: false, sessionTitle: false }, compaction: { enabled: false } },
  });
  const port = Number(new URL(JSON.parse(readFileSync(join(fixture.agent, 'models.json'), 'utf8')).providers.m1.baseUrl).port);
  daemon = await launch(fixture, rust, port, ctl.signal);
  for (let round = startRound; round < startRound + rounds; round++) {
    ctl.signal.throwIfAborted();
    const load = loadavg(), start = performance.now(), states = Object.fromEntries(slots.map((slot) => [slot, 'connect']));
    try {
      const histories = await bounded(Promise.all(slots.map((slot) => runRoot(fixture, fake, daemon, round, slot, states))),
        25_000, `Round ${round + 1}`);
      const elapsedMs = performance.now() - start;
      report.rounds.push({ load, elapsedMs, histories });
      console.log(`${threads} threads, round ${round + 1}: ${histories.length} roots, ${elapsedMs.toFixed(0)} ms, load ${load[0].toFixed(2)}`);
    } catch (error) {
      if (/timed out/.test(error.message)) {
        execFileSync('/usr/bin/sample', [String(daemon.checkedPid()), '1', '1', '-file', `${out}.sample.txt`], { timeout: 8000 });
      }
      report.rounds.push({ load, elapsedMs: performance.now() - start, states, failure: error.message });
      throw error;
    }
  }
  fake.verify();
  daemon.client.close();
  await daemon.stop();
} catch (error) {
  report.failure = error.message;
  if (daemon) console.error(daemon.diagnostics());
  console.error(error);
  process.exitCode = 1;
} finally {
  ctl.abort(new Error('Stress run ended'));
  fake?.close();
  report.frameIssues = report.rounds.flatMap((r) => r.histories ?? []).reduce((total, { counts }) =>
    total + counts.parent.issues.length + counts.child.issues.length, 0);
  if (report.frameIssues) process.exitCode = 1;
  if (daemon) {
    const diagnostics = daemon.diagnostics().split('\n');
    report.panicLines = diagnostics.filter((line) => /panicked at|fatal runtime error/i.test(line));
  }
  try {
    await cleanup(fixture);
  } finally {
    writeFileSync(out, JSON.stringify(report) + '\n', { flag: 'wx', mode: 0o600 });
  }
}
