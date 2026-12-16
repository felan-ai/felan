import { closeSync, openSync, readFileSync, writeSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { FELAN_VERSION } from '../../../original/apps/felan/dist/version.js';
import { capture } from './capture.mjs';
import { connect } from './client.mjs';
import { digest, sessionLabel } from './canonical.mjs';

const codes = new Set(`invalid_request unsupported_operation protocol_mismatch unavailable authentication_required busy
 request_conflict stale_request expired not_found forbidden already_resolved storage_failure ownership_lost resync_required
 indeterminate request_capacity target_mismatch worker_failed invalid_target internal`.trim().split(/\s+/));
const sampled = new Set();
function observed(frame) {
  if (frame.outcome === 'accepted') return { outcome: frame.outcome, result: frame.result };
  const { code, message } = frame.error ?? {};
  const messageClass = [
    [/invalid attach snapshot/i, 'invalid-snapshot'], [/projection failed/i, 'projection-failed'],
    [/not found|does not exist/i, 'not-found'], [/closed/i, 'closed'], [/timed? out|timeout/i, 'timeout'],
    [/permission|forbidden|owned/i, 'permission'], [/model|provider/i, 'model-provider'],
    [/worker/i, 'worker'], [/unavailable/i, 'unavailable'], [/revision|resync/i, 'resync'],
  ].find(([re]) => re.test(message))?.[1] ?? 'other';
  if (process.env.REJECTION_SAMPLE === '1' && !sampled.has(`${code} ${messageClass}`)) {
    sampled.add(`${code} ${messageClass}`);
    console.error(`rejection sample, ${code}, ${messageClass}: ${String(message).slice(0, 400)}`);
  }
  return {
    outcome: frame.outcome,
    error: { code: codes.has(code) ? code : typeof code === 'string' ? `code-${digest(code).slice(0, 16)}` : 'unknown', messageClass },
  };
}

async function hello(client) {
  const reply = await client.request('hello', {
    clientVersion: FELAN_VERSION, protocol: 1, kind: 'tui',
    interactionKinds: ['select', 'confirm', 'input', 'editor', 'tool_approval', 'dependency', 'form'], target: { kind: 'production' },
  });
  if (reply.outcome !== 'accepted') throw new Error('Production hello rejected');
  return reply.result;
}

async function pages(request, params, accept, cursorKey = 'cursor') {
  let cursor;
  const seen = new Set();
  do {
    const frame = await request({ ...params, ...(cursor === undefined ? {} : { cursor }) });
    if (frame.outcome !== 'accepted') { accept(frame); return false; }
    accept(frame);
    cursor = frame.result[cursorKey];
    if (cursor === undefined) return true;
    if (typeof cursor !== 'string' || seen.has(cursor)) throw new Error('Invalid or repeated page cursor');
    seen.add(cursor);
  } while (true);
}

export function memory(pid) {
  try {
    const status = readFileSync(`/proc/${pid}/status`, 'utf8');
    const kb = field => Number(new RegExp(`^${field}:\\s*(\\d+) kB`, 'm').exec(status)?.[1]) || null;
    let availableKiB = null;
    try { availableKiB = Number(/^MemAvailable:\s*(\d+) kB/m.exec(readFileSync('/proc/meminfo', 'utf8'))?.[1]) || null; } catch { /* Not Linux. */ }
    return { rssKiB: kb('VmRSS'), peakKiB: kb('VmHWM'), availableKiB };
  } catch { return { rssKiB: null, peakKiB: null }; }
}

function usingView(records, id, name, fn) {
  const view = records.view(id, name);
  return Promise.resolve().then(() => fn(view.add)).finally(() => view.close());
}

async function session(socket, records, row, ms, discover, roots) {
  const signal = AbortSignal.timeout(ms);
  const notifications = records.view(row.session, 'notifications');
  let client, attachmentId, status = 'read', viewName = 'attach', revision, arrived = () => {};
  try {
    await usingView(records, row.session, 'attach', async add => {
      client = await connect(socket, signal, frame => {
        notifications.add(frame);
        if (frame.session === row.session && Number.isSafeInteger(frame.rev)) { revision = frame.rev; arrived(); }
      });
      const { identity: expected } = await hello(client);
      const reply = await client.request('attach', { expected }, row.session);
      attachmentId = reply.result?.attachmentId;
      add(reply.outcome === 'accepted' ? { outcome: 'accepted', result: { snapshot: reply.result.snapshot } } : observed(reply));
      if (reply.outcome !== 'accepted') status = 'rejected';
      if (!attachmentId) return;
      await inspect(reply.result.snapshot);
    });
  } catch {
    status = signal.aborted ? 'timeout' : 'error';
    await usingView(records, row.session, 'attempt', add => add({ status, view: viewName }));
  } finally {
    if (attachmentId && !signal.aborted) {
      try {
        await usingView(records, row.session, 'detach', async add => {
          const frame = await client.request('detach', { attachmentId }, row.session);
          add(observed(frame));
          if (frame.outcome !== 'accepted' && status === 'read') status = 'partial';
        });
      } catch { status = signal.aborted ? 'timeout' : 'error'; }
    }
    client?.close();
    notifications.close();
  }
  return status;

  async function inspect(snapshot) {
    for (const child of snapshot.children) discover(child.session, { root: child.root, parent: child.parent });
    const ask = (op, params) => client.request(op, params, row.session);
    const list = (op, params, accept, cursor) => pages(p => ask(op, p), params, accept, cursor);
    async function read(name, fn) {
      viewName = name;
      return usingView(records, row.session, name, add => fn(frame => {
        const reply = typeof frame?.outcome === 'string';
        if (reply && frame.outcome !== 'accepted') status = 'partial';
        add(reply ? observed(frame) : frame);
      }));
    }
    // The daemon answers the newest page only for the revision the session has now. Events that follow the
    // attachment advance it, as they do for a client, so the request follows them and is repeated a few times.
    revision ??= snapshot.history.revision;
    await read('history', async add => {
      for (let attempt = 0; ; attempt++) {
        const replies = [];
        const complete = await list('session.history', { branch: snapshot.history.branch, revision }, frame => replies.push(frame));
        const stale = !complete && replies.length === 1 && replies[0].error?.code === 'resync_required';
        if (!stale || attempt === 20) {
          for (const frame of replies) add(frame);
          return;
        }
        await Promise.race([new Promise(resolve => { arrived = resolve; }), sleep(250, undefined, { signal })]);
      }
    });
    await read('tree', async add => {
      for (let attempt = 0; ; attempt++) {
        const replies = [];
        const complete = await list('session.tree', {}, frame => replies.push(frame));
        const stale = !complete && replies.at(-1)?.error?.code === 'resync_required';
        if (!stale || attempt === 5) {
          for (const frame of replies) add(frame);
          return;
        }
        await Promise.race([new Promise(resolve => { arrived = resolve; }), sleep(250, undefined, { signal })]);
      }
    });
    await read('settings', async add => {
      for (const scope of ['session', 'project', 'global']) add(await ask('config.get', { scope }));
    });
    await read('model', add => add({ model: snapshot.model, thinking: snapshot.thinking }));
    await read('tasks', add => add(snapshot.presentation.filter(item => item.kind === 'status' && item.key === 'tasks')));
    await read('interactions', add => add({ interactions: snapshot.interactions }));
    const executions = [];
    await read('executions', add => list('executions.list', { includeDescendants: true }, frame => {
      add(frame);
      if (frame.outcome === 'accepted') {
        for (const item of frame.result.items) {
          executions.push(item);
          if (item.session) discover(item.session.id, { root: item.session.root, parent: item.session.parent });
        }
      }
    }, 'nextCursor'));
    await read('execution-details', async add => {
      for (const entry of executions) add(await ask('executions.read', { executionId: entry.id }));
    });
    // The process panel belongs to the root, so every session of a root lists the same resources. One reading per
    // root is kept, under the first session of that root that opens.
    if (roots.has(snapshot.root)) return;
    roots.add(snapshot.root);
    const resources = [];
    await read('processes', add => list('processes.list', { root: snapshot.root }, frame => {
      add(frame);
      if (frame.outcome === 'accepted') resources.push(...frame.result.entries);
    }));
    await read('process-output', async add => {
      for (const resource of resources) {
        let offset = 0;
        do {
          const limit = Math.max(1, Math.min(64 * 1024, resource.outputOffset - offset));
          const frame = await ask('processes.read', { root: snapshot.root, resourceId: resource.id, offset, limit });
          add(frame);
          if (frame.outcome !== 'accepted' || frame.result.nextOffset <= offset) break;
          offset = frame.result.nextOffset;
        } while (offset < resource.outputOffset);
      }
    });
  }
}

export async function inspect(socket, dir, pid, timeoutMs, limit = Infinity) {
  const records = capture(dir), timing = openSync(join(dir, 'timing.jsonl'), 'w', 0o600);
  const rows = new Map();
  const statuses = { read: 0, rejected: 0, partial: 0, error: 0, timeout: 0 };
  const signal = AbortSignal.timeout(timeoutMs);
  let listing;
  try {
    listing = await connect(socket, signal);
    await hello(listing);
    const complete = await pages(params => listing.request('sessions.list', params), {}, frame => {
      for (const row of frame.result?.entries ?? []) {
        if (rows.has(row.session)) throw new Error('Session appeared on more than one page');
        rows.set(row.session, row);
      }
    });
    if (!complete) throw new Error('Session listing rejected');
    listing.close();
    const discover = (session, info) => {
      if (!rows.has(session)) rows.set(session, { ...info, session, source: 'parent' });
    };
    const listed = rows.size, roots = new Set(), pace = Number(process.env.SESSION_PACE_MS) || 0;
    let count = 0;
    for (const [id, row] of rows) {
      if (count++ >= limit) break;
      const start = performance.now();
      await usingView(records, id, 'listing', add => add(row));
      const status = await session(socket, records, row, timeoutMs, discover, roots);
      statuses[status]++;
      writeSync(timing, `${JSON.stringify({ session: sessionLabel(id), status, ms: Math.round(performance.now() - start), ...memory(pid) })}\n`);
      if (pace) await sleep(pace);
    }
    return { sessions: Math.min(rows.size, limit), listed, discovered: rows.size - listed, ...statuses };
  } finally {
    listing?.close();
    records.close();
    closeSync(timing);
  }
}
