import { createHash } from 'node:crypto';
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { forwarded, registrations, requests } from './cases.mjs';

const pkg = new URL('../../../original/packages/ext-felan-api/dist/', import.meta.url);
const temp = await mkdtemp('/tmp/felan-api-oracle-');
async function record(path, value) {
  const file = new URL(path, import.meta.url);
  const bytes = JSON.stringify(value, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(file, bytes);
  else if (await readFile(file, 'utf8') !== bytes) throw Error(`Stale fixture: ${fileURLToPath(file)}`);
}
function setEnv(env = {}) {
  for (const key of ['FELAN_API_KEY', 'FELAN_API_URL', 'FELAN_DOCS_URL', 'FELAN_TEAM_SLUG']) {
    delete process.env[key];
  }
  Object.assign(process.env, env);
}
function harness(service) {
  const tools = [], capabilities = [];
  return {
    tools,
    capabilities,
    pi: {
      services: { get: () => service },
      registerTool: (t) => tools.push(t),
      registerCapability: (c) => capabilities.push(c),
    },
  };
}
function definition(h) {
  if (!h.tools.length && !h.capabilities.length) return null;
  if (h.tools.length !== 1 || h.capabilities.length !== 1) throw Error('unexpected registration');
  const { name, description, parameters, label, executionMode, promptSnippet, promptGuidelines } = h.tools[0];
  return {
    capability: h.capabilities[0],
    declaration: { name, description, parameters },
    label,
    executionMode,
    promptSnippet,
    promptGuidelines,
  };
}
async function collect() {
  const { default: extension, createFelanApiExtension } = await import(new URL('extension.js', pkg));
  const { createFelanPlatformService } = await import(new URL('service.js', pkg));
  setEnv();
  const base = harness({});
  extension(base.pi);
  await record('../src/definition.json', definition(base));
  await record('requirements.json', extension.serviceRequirements);
  const rows = [];
  for (const c of registrations) {
    setEnv(c.env);
    const h = harness(c.service ? { teamSlug: c.teamSlug } : undefined);
    let error;
    try {
      (c.options ? createFelanApiExtension(c.options) : extension)(h.pi);
    } catch (e) {
      error = e.message;
    }
    rows.push({ ...c, registration: definition(h), error });
  }
  await record('registrations.json', rows);
  setEnv();
  const rotation = [];
  let authorization;
  const standalone = createFelanApiExtension({
    fetch: async (_url, init) => {
      authorization = init.headers.Authorization;
      return new Response('ok');
    },
  });
  for (const key of [null, 'test-first', 'test-rotated', null]) {
    setEnv(key ? { FELAN_API_KEY: key } : {});
    authorization = null;
    const h = harness();
    standalone(h.pi);
    if (h.tools.length) await h.tools[0].execute('call', { path: 'openapi.json' });
    rotation.push({ key, active: h.tools.length === 1, authorization });
  }
  await record('rotation.json', rotation);
  const result = {
    content: [{ type: 'text', text: 'bounded fixture' }],
    details: { method: 'GET', path: '/api/v1/test', ok: true, truncated: false },
  };
  const calls = [];
  for (const input of forwarded) {
    const controller = new AbortController();
    let request, sameSignal;
    const h = harness({
      execute(args, signal) {
        request = args;
        sameSignal = signal === controller.signal;
        return result;
      },
    });
    extension(h.pi);
    calls.push({
      input,
      result: await h.tools[0].execute('call', input, controller.signal),
      request,
      sameSignal,
    });
  }
  await record('forwarded.json', calls);
  const executions = [];
  for (const c of requests) {
    setEnv(c.env);
    const controller = new AbortController();
    let called;
    if (c.fault === 'cancel-before') controller.abort();
    const fetch = async (url, init) => {
      init.signal.throwIfAborted();
      called = {
        url: url.href,
        method: init.method,
        headers: init.headers,
        redirect: init.redirect,
        body: init.body,
      };
      if (c.fault === 'network') throw Error('network');
      if (c.fault === 'read') {
        return new Response(
          new ReadableStream({
            start(c) {
              c.error(Error('read'));
            },
          }),
        );
      }
      if (c.fault === 'cancel') {
        controller.abort(new Error('caller aborted'));
        throw controller.signal.reason;
      }
      if (c.fault === 'timeout') {
        await new Promise((_, reject) =>
          init.signal.addEventListener('abort', () => reject(init.signal.reason), { once: true })
        );
      }
      const reply = c.reply ?? { text: '{"a":1}', type: 'application/json' };
      const text = (reply.prefix ?? '') + reply.text.repeat(reply.repeat ?? 1);
      return new Response(reply.status === 204 ? null : text, {
        status: reply.status,
        headers: { 'content-type': reply.type ?? 'text/plain' },
      });
    };
    const h = harness();
    createFelanApiExtension({ apiKey: 'test-key', ...c.options, fetch })(h.pi);
    const request = c.bodyRepeat ? { ...c.request, body: 'é'.repeat(c.bodyRepeat) } : c.request;
    let expected, digest, error;
    try {
      expected = await h.tools[0].execute('call', request, controller.signal);
      if (c.reply?.repeat) {
        digest = createHash('sha256').update(JSON.stringify(expected)).digest('hex');
        expected = undefined;
      }
    } catch (e) {
      error = e.message;
    }
    executions.push({ ...c, called, expected, digest, error });
  }
  await record('requests.json', executions);
  const explicit = [];
  for (const key of ['apiKey', 'baseUrl', 'docsBaseUrl', 'fetch']) {
    const options = {
      apiKey: 'key',
      baseUrl: 'https://fixture.invalid',
      docsBaseUrl: 'https://docs.invalid',
      fetch() {
        throw Error('unexpected fetch');
      },
    };
    options[key] = key === 'fetch' ? undefined : ' ';
    try {
      createFelanPlatformService(options);
      throw Error('accepted');
    } catch (e) {
      explicit.push({ key, error: e.message });
    }
  }
  await record('explicit.json', explicit);
}
try {
  for (
    const [k, d] of Object.entries({
      HOME: 'home',
      FELAN_AGENT_DIR: 'agent',
      PI_CODING_AGENT_DIR: 'pi',
      TMPDIR: 'tmp',
    })
  ) {
    process.env[k] = `${temp}/${d}`;
    await mkdir(process.env[k]);
  }
  const keepAlive = setInterval(() => {}, 60_000);
  try {
    await access(new URL('extension.js', pkg));
    await collect();
  } catch (e) {
    if (e.code !== 'ENOENT' && !(e.code === 'ERR_MODULE_NOT_FOUND' && e.message.includes('/dist/'))) throw e;
    if (e.code === 'ENOENT' && !e.path?.includes('/dist/')) throw e;
    console.error(`Skipping live Felan API oracle: built TypeScript package missing. ${e.message}`);
  } finally {
    clearInterval(keepAlive);
  }
} finally {
  await rm(temp, { recursive: true, force: true });
}
