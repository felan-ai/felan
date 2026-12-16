import { access, mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { cases } from './cases.mjs';

const entry = new URL('../../../original/packages/ext-context/dist/index.js', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const temp = await mkdtemp('/tmp/felan-context-oracle-');

async function record(path, value) {
  const file = new URL(path, import.meta.url);
  const text = value.map((row) => JSON.stringify(row)).join('\n') + '\n';
  if (process.argv.includes('--write')) await writeFile(file, text);
  else if (await readFile(file, 'utf8') !== text) throw Error(`Stale fixture: ${file.pathname}`);
}

try {
  for (const [key, dir] of Object.entries({
    HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp',
  })) {
    process.env[key] = join(temp, dir);
    await mkdir(process.env[key]);
  }
  if (!(await Promise.all([entry, core].map((p) => access(p).then(() => true, () => false)))).every(Boolean)) {
    console.error('Skipping live context oracle: built TypeScript package is missing.');
  } else {
    const { default: extension } = await import(entry);
    const { HostAgentRuntime } = await import(core);
    const rows = [];
    for (const test of cases) rows.push(await replay(extension, HostAgentRuntime, test));
    await record('./reference.jsonl', rows);
    console.log(`Checked ${rows.length} TypeScript context scenarios${process.argv.includes('--write') ? ' and wrote fixtures' : ''}.`);
  }
} catch (error) {
  if (error.code !== 'ERR_MODULE_NOT_FOUND' || !error.message.includes('/dist/')) throw error;
  console.error(`Skipping live context oracle: built TypeScript dependency is missing. ${error.message}`);
} finally {
  await rm(temp, { recursive: true, force: true });
}

async function replay(extension, HostAgentRuntime, test) {
  const root = join(temp, test.name);
  const cwd = join(root, 'workspace');
  await mkdir(cwd, { recursive: true });
  const expand = (text) => typeof text === 'string'
    ? text.replaceAll('$CWD', cwd).replaceAll('$ROOT', root)
    : text;
  const path = (p) => resolve(cwd, expand(p));
  const put = async (p, content) => {
    const file = path(p);
    await mkdir(dirname(file), { recursive: true });
    await writeFile(file, typeof content === 'string' ? content : Uint8Array.from(content));
  };
  for (const [p, bytes] of Object.entries(test.files)) await put(p, bytes);
  for (const [p, target] of Object.entries(test.links ?? {})) {
    const file = path(p);
    await mkdir(dirname(file), { recursive: true });
    const kind = relative(root, path(target)) === 'outside' ? 'junction' : 'file';
    await symlink(path(target), file, kind);
  }
  const sessionStorageRoot = join(root, "session"), agentStorageRoot = join(root, "agent");
  await Promise.all([mkdir(sessionStorageRoot), mkdir(agentStorageRoot)]);
  const runtime = new HostAgentRuntime(cwd, { sessionStorageRoot, agentStorageRoot });
  const capabilities = [], hooks = {}, commands = new Map(), reads = [], statuses = [],
    notifications = [], stderr = [], contexts = [];
  const normalize = (text) => text.replaceAll(cwd + sep, '$CWD/').replaceAll(cwd, '$CWD').replaceAll(root, '$ROOT');
  const ctx = {
    cwd, hasUI: true,
    ui: {
      setStatus: (key, value) => statuses.push([key, value ?? null]),
      notify: (message, level) => notifications.push([normalize(message), level]),
    },
  };
  await extension({
    runtime: { readFile: (p) => { reads.push(normalize(p)); return runtime.readFile(p); } },
    registerCapability: (cap) => capabilities.push(cap),
    on: (name, handler) => hooks[name] = handler,
    registerCommand: (name, declaration) => commands.set(name, declaration),
  });
  const emit = (type, event) => hooks[type]?.({ type, ...event }, ctx);
  const actualNow = Date.now;
  const actualError = console.error;
  let time = 1700000000000;
  try {
    Date.now = () => time++;
    console.error = (text) => stderr.push(normalize(text));
    for (const step of test.steps) {
      switch (step.op) {
        case 'read': await emit('tool_result', {
          toolName: step.toolName, isError: step.isError, input: { path: expand(step.path) },
        }); break;
        case 'input': await emit('input', { text: expand(step.text), source: 'interactive' }); break;
        case 'write': await put(step.path, step.content); break;
        case 'start': await emit('session_start', { reason: 'new' }); break;
        case 'compact': await emit('session_compact', {}); break;
        case 'context': {
          const { messages } = step;
          const result = await emit('context', { messages });
          contexts.push((result?.messages ?? messages).map((m) =>
            typeof m.content === 'string' ? { ...m, content: normalize(m.content) } : m));
          break;
        }
        case 'command':
          ctx.hasUI = step.hasUI;
          await commands.get('progressive-context').handler('', ctx);
          ctx.hasUI = true;
          break;
        default: throw Error(`Unknown operation ${step.op}`);
      }
    }
  } finally {
    Date.now = actualNow;
    console.error = actualError;
  }
  const registration = {
    capabilities,
    hooks: Object.keys(hooks),
    commands: [...commands].map(([name, { description }]) => ({ name, description })),
  };
  return { ...test, expected: { registration, reads, statuses, notifications, stderr, contexts } };
}
