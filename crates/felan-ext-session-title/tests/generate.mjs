import assert from 'node:assert/strict';
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { setImmediate as tick } from 'node:timers/promises';
import { behavior, defaultAvailable, defaultModel, defaultPrompt, defaultResponse, terminal } from './cases.mjs';

const packageRoot = new URL('../../../original/packages/ext-session-title/', import.meta.url);
const extensionEntry = new URL('dist/index.js', packageRoot);
const coreEntry = new URL('../agent-core/dist/index.js', packageRoot);
const temp = await mkdtemp('/tmp/felan-session-title-oracle-');

async function record(name, bytes) {
  const file = new URL(name, import.meta.url);
  if (process.argv.includes('--write')) await writeFile(file, bytes);
  else assert.equal(bytes, await readFile(file, 'utf8'), `Stale fixture: ${name}`);
}

try {
  for (const [k, d] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[k] = `${temp}/${d}`;
    await mkdir(process.env[k]);
  }
  await Promise.all([access(extensionEntry), access(coreEntry)]);
  if (new Intl.Collator().resolvedOptions().locale !== 'en-US') {
    throw new Error('Run the oracle with LC_ALL=en_US.UTF-8 LANG=en_US.UTF-8.');
  }
  const original = await import(extensionEntry);
  const core = await import(coreEntry);
  const manifest = JSON.parse(await readFile(new URL('package.json', packageRoot), 'utf8'));
  const registration = { name: manifest.name, entries: {} };
  const rows = [];
  const defaults = { defaultAvailable, defaultModel, defaultPrompt, defaultResponse };
  for (const scenario of behavior) {
    const { entry, checkpoints } = await run(original, core, scenario);
    const kind = scenario.fields.entry ?? 'models';
    if (registration.entries[kind]) assert.deepEqual(entry, registration.entries[kind]);
    else registration.entries[kind] = entry;
    rows.push({ ...scenario, checkpoints });
  }
  await record('registration.json', JSON.stringify({ ...registration, defaults }, null, 2) + '\n');
  await record('behavior.jsonl', rows.map(row => JSON.stringify(row)).join('\n') + '\n');
  await record('terminal.jsonl', terminal.map(([label, name, cwd]) => JSON.stringify({
    label, name, cwd, title: original.formatSessionTerminalTitle(name ?? undefined, cwd),
  })).join('\n') + '\n');
  const verb = process.argv.includes('--write') ? 'Recorded' : 'Matched';
  console.log(`${verb} ${Object.keys(registration.entries).length} registration cases, ${rows.length} behavior cases, and ${terminal.length} terminal titles.`);
} catch (error) {
  const missingEntry = error.code === 'ENOENT' && [extensionEntry.pathname, coreEntry.pathname].includes(error.path);
  const missingDist = error.code === 'ERR_MODULE_NOT_FOUND' && error.message.includes('/dist/');
  if (!missingEntry && !missingDist) throw error;
  console.error('Skipping live session-title oracle: built TypeScript dependency is missing.');
} finally {
  await rm(temp, { recursive: true, force: true });
}

async function run(original, core, { fields, steps }) {
  const hooks = {};
  const registrations = { hooks: [], tools: [], commands: [], shortcuts: [], capabilities: [] };
  const events = [];
  const checkpoints = [];
  const kind = fields.entry ?? 'models';
  let name = fields.name;
  let available = fields.models ?? defaultAvailable;
  let release, discoverySignal, completionSignal, deadline, shutdown;
  let stopped = false;
  const ids = new Map();
  const completed = new Set();
  const counters = {};
  const next = key => (fields[key] ?? [])[counters[key] = (counters[key] ?? -1) + 1] ?? {};
  const id = raw => {
    assert.match(raw, /^[a-f0-9]{8}-[a-f0-9]{4}-7[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/);
    if (!ids.has(raw)) ids.set(raw, `<request-${ids.size + 1}>`);
    return ids.get(raw);
  };
  const log = level => (fields, message) => events.push({ op: 'log', level, fields: {
    ...fields, ...(fields.requestId ? { requestId: id(fields.requestId) } : {}),
  }, message });
  const logger = { ...core.createSilentLogger(), debug: log('debug'), warn: log('warn') };
  const context = {
    mode: fields.mode ?? 'tui', hasUI: false,
    model: fields.current === null ? undefined : { ...defaultModel, ...fields.current },
    sessionManager: {
      getSessionId: () => 'session-1',
      getEntries: () => fields.priorRole ? [{ type: 'message', message: { role: fields.priorRole } }] : [],
      getHeader: () => ({ parentSession: fields.parent }),
    },
    ui: { notify: (message, level) => {
      events.push({ op: 'notify', level, message });
      if (fields.notifyError) throw new Error('no UI');
    } },
  };
  const api = {
    runtime: { logger }, getSessionName: () => name,
    setSessionName: title => {
      events.push({ op: 'rename', title });
      const spec = next('rename');
      if (spec.error) throw new Error(spec.error);
      name = title;
    },
    on: (hook, handler) => { hooks[hook] = handler; registrations.hooks.push(hook); },
    registerTool: t => registrations.tools.push(t.name),
    registerCommand: name => registrations.commands.push(name),
    registerShortcut: key => registrations.shortcuts.push(key),
    registerCapability: c => registrations.capabilities.push(c.id),
  };
  async function gate(spec, signal) {
    if (spec.wait === 'resolve') await new Promise(resolve => { release = resolve; });
    if (spec.wait === 'abort') await new Promise((_, reject) => {
      const abort = () => reject(new Error('aborted by fake provider'));
      if (signal.aborted) abort();
      else signal.addEventListener('abort', abort, { once: true });
    });
    if (spec.error) throw new Error(spec.error);
  }
  function recordCompletion(context, { signal, ...options }) {
    assert.ok(!completed.has(options.sessionId));
    completed.add(options.sessionId);
    assert.ok(signal instanceof AbortSignal);
    assert.equal(signal, discoverySignal);
    completionSignal = signal;
    return {
      context: { ...context, messages: context.messages.map(msg => {
        assert.ok(Number.isSafeInteger(msg.timestamp) && msg.timestamp > 0);
        return { ...msg, timestamp: '<timestamp>' };
      }) },
      options: { ...options, sessionId: id(options.sessionId), signal: signal.aborted },
    };
  }
  async function response(spec, signal) {
    await gate(spec, signal);
    const text = spec.textUtf16 ? String.fromCharCode(...spec.textUtf16) : spec.text;
    return { ...defaultResponse,
      content: spec.content ?? (text === undefined ? defaultResponse.content : [{ type: 'text', text }]),
      stopReason: spec.stopReason ?? defaultResponse.stopReason,
    };
  }
  const modelsService = {
    getAvailable: async (provider, { signal }) => {
      discoverySignal = signal;
      completionSignal = undefined;
      events.push({ op: 'discovery', provider, signal: signal.aborted });
      const spec = next('discovery');
      await gate(spec, signal);
      const snapshot = available;
      if (spec.revoke) available = [];
      return snapshot;
    },
    completeSimple: async (reference, context, options) => {
      events.push({ op: 'complete', reference, ...recordCompletion(context, options) });
      if (!available.some(model => model.provider === reference.provider && model.id === reference.id)) {
        throw new Error('Model is outside current authenticated scope');
      }
      events.push({ op: 'dispatch', reference });
      return response(next('complete'), options.signal);
    },
    streamSimple() { throw new Error('Unexpected streaming request'); },
    getAvailableOfType() { throw new Error('Unexpected image discovery'); },
    generateImages() { throw new Error('Unexpected image request'); },
  };
  const host = {
    async prepare({ signal, ...request }) {
      discoverySignal = signal;
      completionSignal = undefined;
      events.push({ op: 'prepare', ...request, signal: signal.aborted });
      const spec = next('prepare');
      await gate(spec, signal);
      if (spec.decline) return undefined;
      return { prompt: spec.prompt ?? request.prompt,
        provider: spec.provider ?? request.currentModel.provider, models: available, preferredModel: fields.preferred };
    },
    async complete({ sessionId, requestId, model, context, options }) {
      assert.equal(requestId, options.sessionId);
      events.push({ op: 'complete', sessionId, requestId: id(requestId), model, ...recordCompletion(context, options) });
      return response(next('complete'), options.signal);
    },
    ...(fields.persist ? { async setTitleIfMissing({ requestId, response, ...request }) {
      const wellFormed = { ...response, content: response.content.map(block => block.type === 'text'
        ? { ...block, text: block.text.toWellFormed() } : block) };
      events.push({ op: 'persist', ...request, requestId: id(requestId), response: wellFormed });
      const spec = next('persist');
      await gate(spec, completionSignal);
      return !spec.decline;
    } } : {}),
    ...((fields.reportError ?? 'present') === 'absent' ? {} : { reportError(failure) {
      events.push({ op: 'error', ...failure, error: failure.error.message });
      if (fields.reportError === 'throw') throw new Error('failed to report error');
    } }),
    reportSkip(skip) {
      events.push({ op: 'skip', ...skip });
      if (fields.reportSkip === 'throw') throw new Error('failed to report skip');
    },
  };
  const extension = kind === 'explicit'
    ? original.createSessionTitleExtension(host, { maxAttempts: fields.maxAttempts }) : original.default;
  const requirements = extension.serviceRequirements ?? {};
  const registry = core.createFelanServiceRegistry();
  if (kind === 'models') registry.set(core.MODELS_SERVICE, modelsService);
  api.services = core.createExtensionServiceAccess(registry, requirements);
  extension(api);
  const entry = {
    required: (requirements.required ?? []).map(service => service.key),
    optional: (requirements.optional ?? []).map(service => service.key),
    ...registrations,
  };
  const savedTimeout = AbortSignal.timeout;
  AbortSignal.timeout = ms => {
    assert.equal(ms, 30_000);
    deadline = new AbortController();
    return deadline.signal;
  };
  try {
    for (const raw of steps) {
      const step = typeof raw === 'string' ? { op: raw } : raw;
      if (step.op === 'user' || step.op === 'custom') {
        const event = step.op === 'user' ? { messageType: 'user', prompt: step.prompt ?? defaultPrompt }
          : { messageType: 'custom', message: { role: 'custom', customType: 'background', content: 'Background update', display: false, timestamp: 0 } };
        let error;
        try { assert.equal(hooks.before_agent_start?.(event, context), undefined); }
        catch (e) { if (e instanceof assert.AssertionError) throw e; else error = e.message; }
        if (error) events.push({ op: 'hook-error', event: 'before_agent_start', error });
      } else if (step.op === 'name') name = step.name;
      else if (step.op === 'models') available = step.models;
      else if (step.op === 'release') { assert.ok(release); release(); release = undefined; }
      else if (step.op === 'timeout') deadline.abort(new DOMException('The operation was aborted due to timeout', 'TimeoutError'));
      else if (step.op === 'shutdown-start') {
        shutdown = hooks.session_shutdown().then(() => { stopped = true; });
      } else if (step.op === 'shutdown-join') await shutdown;
      else if (step.op === 'shutdown') await hooks.session_shutdown?.();
      else if (step.op !== 'before-timeout') assert.fail(`Unknown step: ${step.op}`);
      await tick();
      if (['shutdown-start', 'before-timeout', 'timeout'].includes(step.op)) events.push({
        op: 'signals', discovery: discoverySignal?.aborted ?? null, complete: completionSignal?.aborted ?? null,
        ...(step.op === 'shutdown-start' ? { drained: stopped } : {}),
      });
      checkpoints.push({ events: events.splice(0), name: name ?? null });
    }
  } finally {
    AbortSignal.timeout = savedTimeout;
  }
  return { entry, checkpoints };
}
