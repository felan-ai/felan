import { access, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { gzipSync } from 'node:zlib';
import { activeModel, branch, cases, defaultResponse, expiryMessages, prepared } from './hook-cases.mjs';

const pkg = new URL('../../../original/packages/ext-session-compaction/dist/index.js', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const scratch = await mkdtemp('/tmp/felan-compaction-hook-');
try {
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = `${scratch}/${name}`;
    await mkdir(process.env[key]);
  }
  await Promise.all([access(pkg), access(core)]);
  const { default: extension } = await import(pkg);
  const { createLogger } = await import(core);
  const recordings = [];
  for (const spec of cases) recordings.push({ spec, trace: await run(extension, createLogger, spec) });
  const fixture = JSON.stringify({ activeModel, branch, defaultResponse, expiryMessages, prepared, cases: recordings }) + '\n';
  if (process.argv.includes('--write')) {
    await writeFile(new URL('./hook-fixture.json.gz', import.meta.url), gzipSync(fixture, { level: 9 }));
  } else process.stdout.write(fixture);
} catch (error) {
  if (error.code !== 'ENOENT' && !(error.code === 'ERR_MODULE_NOT_FOUND' && error.message.includes('/dist/'))) throw error;
  console.error(`SKIP: built TypeScript dependency for the compaction hook is missing. ${error.message}`);
  process.exitCode = 77;
} finally {
  await rm(scratch, { recursive: true, force: true });
}

async function run(extension, createLogger, spec) {
  const trace = [];
  const registrations = new Map();
  const ids = new Map();
  function normalizeId(id) {
    if (!/^[\da-f]{8}-[\da-f]{4}-7[\da-f]{3}-[89ab][\da-f]{3}-[\da-f]{12}$/.test(id)) throw Error(`Invalid attempt ID: ${id}`);
    if (!ids.has(id)) ids.set(id, `<attempt-${ids.size + 1}>`);
    return ids.get(id);
  }
  let now = 1_800_000_000_000;
  const timers = new Map();
  const originalNow = Date.now;
  const originalSetTimeout = globalThis.setTimeout;
  const originalClearTimeout = globalThis.clearTimeout;
  Date.now = () => now;
  globalThis.setTimeout = (fn, delay) => {
    const handle = { unref: () => handle };
    timers.set(handle, { fn, at: now + delay });
    return handle;
  };
  globalThis.clearTimeout = (handle) => { timers.delete(handle); };
  try {
    const entries = spec.expiry ? expiryMessages.map((message, index) => {
      const timestamp = now - (index === 2 ? 0 : (3 - index) * 1_000);
      return { type: 'message', id: ['earlier', 'keep-1', 'reply'][index], parentId: [null, 'earlier', 'keep-1'][index],
        timestamp: new Date(timestamp).toISOString(), message: { ...message, timestamp } };
    }) : spec.branch ?? branch;
    let controller;
    const logger = createLogger({ level: 'debug', destination: { write(record) {
      if (spec.loggerFails) throw Error('logger failed');
      trace.push({ op: 'log', level: record.level, time: '<timestamp>', fields: record.fields, msg: record.msg });
    } } });
    await extension({
      config: spec.config ?? {},
      runtime: { logger, ...(spec.classifier === undefined ? {} : { classifier: { async classify(state, questions, signal) {
        if (signal !== controller.signal) throw Error('Classifier received the wrong abort signal');
        trace.push({ op: 'classify', state, questions, signal: signal.aborted });
        if (spec.classifier.abort) controller.abort();
        if (spec.classifier.error) throw Error(spec.classifier.error);
        return {
          answers: Object.fromEntries(spec.classifier.answer ? Object.keys(questions).map(key => [key, spec.classifier.answer]) : []),
          ...(spec.classifier.metadata === undefined ? {} : { metadata: spec.classifier.metadata }),
        };
      } } }) },
      on(name, fn) { registrations.set(name, [...(registrations.get(name) ?? []), fn]); },
      registerTool() {},
      appendEntry(customType, data) {
        trace.push({ op: 'diagnostic', customType, data: { ...data, attemptId: normalizeId(data.attemptId) } });
      },
      getSettings() {
        if (spec.settingsError) throw Error(spec.settingsError);
        return JSON.parse(JSON.stringify(spec.settings ?? {}), (_, value) => value?.nonFinite ? Number(value.nonFinite) : value);
      },
    });
    const ctx = {
      model: spec.noModel ? undefined : { ...activeModel, ...spec.model }, thinkingLevel: 'off',
      scopedModels: (spec.scoped ?? []).map(model => ({ model })),
      modelRegistry: {
        getAvailable: () => spec.available ?? [],
        async complete(model, context, options) {
          if (options.signal !== controller.signal) throw Error('Model received the wrong abort signal');
          for (const message of context.messages) {
            if (message.timestamp !== now) throw Error('Expected a fresh request timestamp');
            message.timestamp = '<timestamp>';
          }
          trace.push({ op: 'complete', model, context, options: { ...options, signal: options.signal.aborted, sessionId: normalizeId(options.sessionId) } });
          now += spec.latencyMs ?? 0;
          if (spec.modelError) throw Error(spec.modelError);
          return spec.response ?? defaultResponse;
        },
      },
      sessionManager: { getSessionId: () => 'session-1', getBranch: () => entries },
      isIdle: () => true,
      hasPendingMessages: () => false,
      getContextUsage: () => ({ tokens: spec.contextTokens ?? 200_000 }),
      compact() { trace.push({ op: 'compact' }); },
      ui: { notify(message, type) { trace.push({ op: 'notify', message, type }); } },
    };
    async function emit(name, event) {
      let reply;
      for (const handler of registrations.get(name) ?? []) {
        const candidate = await handler(event, ctx);
        if (candidate !== undefined) reply = candidate;
      }
      return reply;
    }
    if (spec.expiry) {
      await emit('agent_settled', { aborted: false });
      now += 280_000;
      for (const [handle, timer] of timers) {
        if (timer.at > now) continue;
        timers.delete(handle);
        timer.fn();
      }
      if (spec.noModelAfterSchedule) ctx.model = undefined;
    }
    if (spec.onlySchedule) return trace;
    for (const aborted of spec.repeat ? [spec.aborted, false] : [spec.aborted]) {
      controller = new AbortController();
      if (aborted) controller.abort();
      const preparation = { ...prepared, ...spec.preparation };
      preparation.isSplitTurn = preparation.turnPrefixMessages.length > 0;
      preparation.fileOps = Object.fromEntries(Object.entries(preparation.fileOps).map(([key, values]) => [key, new Set(values)]));
      try {
        const reply = await emit('session_before_compact', { preparation, branchEntries: entries,
          reason: spec.reason ?? 'manual', willRetry: spec.willRetry ?? false, signal: controller.signal });
        if (reply?.compaction?.details?.attemptId !== undefined) {
          reply.compaction.details.attemptId = normalizeId(reply.compaction.details.attemptId);
        }
        trace.push({ op: 'reply', value: reply ?? null });
      } catch (error) {
        trace.push({ op: 'hookError', error: error.message, event: 'session_before_compact' });
        trace.push({ op: 'reply', value: null });
      }
    }
    return trace;
  } finally {
    Date.now = originalNow;
    globalThis.setTimeout = originalSetTimeout;
    globalThis.clearTimeout = originalClearTimeout;
  }
}
