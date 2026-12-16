import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import crypto from 'node:crypto';
import { syncBuiltinESMExports } from 'node:module';
import { offlineEnvironment } from '../../../migration/tools/offline-environment.mjs';
import { cases } from './cases.mjs';

const original = new URL('../../../original/packages/ext-rtk-optimizer/dist/', import.meta.url);
const core = new URL('../../agent-core/dist/index.js', original);
const file = new URL('./oracle.jsonl', import.meta.url);
const temp = await mkdtemp('/tmp/felan-rtk-oracle-');
try {
  for (const [key, name] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[key] = `${temp}/${name}`;
    await mkdir(process.env[key]);
  }
  Object.assign(process.env, offlineEnvironment(temp));
  let available = true;
  try { await Promise.all([access(core), access(new URL('index.js', original))]); }
  catch { available = false; console.warn('SKIP: ext-rtk-optimizer or agent-core dist is missing.'); }
  if (available) {
    const fixture = (await generate()).map(row => JSON.stringify(row)).join('\n') + '\n';
    if (process.argv.includes('--write')) await writeFile(file, fixture);
    else if (await readFile(file, 'utf8') !== fixture) throw Error('RTK oracle differs.');
  }
} finally {
  await rm(temp, { recursive: true, force: true });
}

async function generate() {
  const { default: extension, RTK_OPTIMIZER_CONFIG: config, rtkOptimizerConfigFromSettings } = await import(new URL('index.js', original));
  const { RUNTIME_DEPENDENCIES_SERVICE, resolveExtensionConfigs } = await import(core);
  const settings = { mode: 'suggest', stripAnsi: false, truncateMaxChars: 20000 };
  const invalid = [{ mode: 'measure' }, { truncateMaxChars: 999 }, { smartTruncateMaxLines: 40.1 }, { enabled: 'yes' }, { surprise: true }];
  const runtimeConfig = (values) => rtkOptimizerConfigFromSettings(resolveExtensionConfigs([config], values === undefined ? [] : [{ extensionId: config.id, source: 'settings', values }]).get(config.id));
  const configRow = { config: { id: config.id, title: config.title, fields: Object.fromEntries(Object.entries(config.fields).map(([k, f]) => [k, { type: f.type, default: f.default, description: f.description, values: f.values }])) },
    defaults: runtimeConfig(), override: { settings, resolved: runtimeConfig(settings) },
    invalid: invalid.map(values => ({ values, error: capture(() => runtimeConfig(values)) })),
  };
  if (extension.serviceRequirements.optional[0] !== RUNTIME_DEPENDENCIES_SERVICE) throw Error('Unexpected service contract');

  const uuidOriginal = crypto.randomUUID;
  const nowOriginal = Date.now;
  let index;
  Date.now = () => 1712345678901;
  crypto.randomUUID = () => `00000000-0000-4000-8000-${String(++index).padStart(12, '0')}`;
  syncBuiltinESMExports();
  const rows = [configRow];
  try {
    for (const spec of cases) {
      index = 0;
      rows.push(await scenario(extension, RUNTIME_DEPENDENCIES_SERVICE, spec));
    }
  } finally {
    Date.now = nowOriginal;
    crypto.randomUUID = uuidOriginal;
    syncBuiltinESMExports();
  }
  return rows;
}

function capture(fn) {
  try { fn(); } catch (e) { return e.message; }
  throw Error('Expected validation failure');
}

async function scenario(extension, contract, spec) {
  const hooks = {};
  const commands = {};
  const tools = [], capabilities = [], exec = [], notifications = [], saves = [], setup = [], writes = [];
  const scopes = {};
  let pending = spec.hostSetup, checks = [];
  let version = spec.version ?? 'rtk 1.0.0';
  const storage = () => {
    const files = new Map(), root = '/agent-storage';
    return { root, mkdir: async () => {},
      readFile: async path => {
        if (!files.has(path)) throw Error('missing');
        return files.get(path);
      },
      writeFile: async (path, data) => {
        if (spec.refuseWrite) throw Error('read-only');
        writes.push([path, new TextDecoder().decode(data)]);
        files.set(path, data);
      },
      listFiles: async (path, options) => {
        const prefix = path.startsWith(root + '/') ? path.slice(root.length + 1) : path;
        return [...files.keys()].filter(k => k.startsWith(prefix + '/')).slice(0, options?.limit);
      },
      remove: async path => { for (const key of files.keys()) if (key === path || key.startsWith(path + '/')) files.delete(key); },
    };
  };
  const runtime = {
    kind: 'host', cwd: '/workspace', storage: scope => scopes[scope] ??= storage(),
    exec: async (program, args, options) => {
      const ok = (stdout = '') => ({ stdout, stderr: '', code: 0, killed: false });
      const error = (code, stderr) => ({ stdout: '', stderr, code, killed: false });
      let reply;
      if (args[0] === '--version') reply = version && (program === 'rtk' || spec.managed) ? ok(version + '\n') : error(127, 'not found');
      else if (args[0] === 'rewrite') reply = args[1] === 'denied' ? error(2, 'policy') : ok(`rtk ${args[1]}\n`);
      else if (program === '/usr/bin/env' && args.includes('gain') && spec.gain) reply = ok(JSON.stringify(spec.gain));
      else throw Error(`Unexpected exec: ${program} ${JSON.stringify(args)}`);
      exec.push({ program, args, options, reply });
      return reply;
    },
  };
  const provider = (spec.installs || spec.hostSetup) && {
    ...(spec.hostSetup ? { async installing(request) {
      checks.push(request);
      return pending;
    } } : {}),
    async install(request, { signal }) {
      const outcome = spec.installs[setup.length];
      setup.push({ request, aborted: signal.aborted });
      if (outcome === 'error') throw Error('Provider failed');
      if (outcome === 'installed') { version = 'rtk 0.45.0'; return { status: outcome }; }
      if (outcome === 'unavailable' || outcome === 'cancelled') return { status: outcome, message: 'Host denied setup.' };
      throw Error('Unexpected setup request');
    },
  };
  await extension({ runtime, config: spec.config ?? {}, agentDir: '/agent',
    services: { get: key => { if (key !== contract) throw Error('Unknown contract'); return provider; } },
    ui: { notify: async ({ text, level }) => { notifications.push(['portable', text, level]); } },
    savings: spec.savings ? { report: async m => { saves.push(m); } } : undefined,
    on: (name, handler) => { if (hooks[name]) throw Error(`Duplicate hook: ${name}`); hooks[name] = handler; },
    registerCommand: (name, command) => { commands[name] = command; },
    registerTool: definition => { tools.push(definition); },
    registerCapability: c => { capabilities.push(c); },
  });
  const ctx = { cwd: runtime.cwd, hasUI: spec.hasUI ?? true, ui: { notify: (text, level) => { notifications.push(['context', text, level]); } } };
  const traces = [];
  let guidelines = [];
  for (const step of spec.steps) {
    const { op, model, ...event } = structuredClone(step);
    ctx.model = model;
    if (step.hostSetup) {
      pending = false;
      if (step.hostSetup === 'ready') version = 'rtk 0.45.0';
    }
    let reply;
    if (op === 'command') {
      try { await commands.rtk.handler(step.args, ctx); reply = null; } catch (e) { reply = { error: e.message }; }
    } else if (op === 'completion') reply = commands.rtk.getArgumentCompletions(step.prefix);
    else {
      if (op === 'before_agent_start') event.systemPromptOptions = { promptGuidelines: step.usePrevious ? guidelines.slice() : ['base'] };
      reply = await hooks[op](event, ctx) ?? null;
      if (op === 'tool_call') reply = { reply, input: event.input };
      if (op === 'tool_result' && reply !== null) reply = { content: reply.content ?? event.content, details: reply.details ?? event.details, isError: reply.isError ?? event.isError };
      if (op === 'tool_execution_update') reply = event.partialResult;
      if (op === 'tool_execution_end') reply = event.result;
      if (op === 'before_agent_start') reply = guidelines = event.systemPromptOptions.promptGuidelines;
    }
    traces.push({ reply, exec: exec.splice(0), notifications: notifications.splice(0), saves: saves.splice(0), writes: writes.splice(0), ...(spec.hostSetup ? { installing: checks.splice(0) } : {}) });
  }
  return { spec, registration: { hooks: Object.keys(hooks), commands: Object.entries(commands).map(([name, c]) => [name, c.description]), tools, capabilities }, traces, setup };
}
