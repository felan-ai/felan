import assert from 'node:assert/strict';
import { fork, spawn } from 'node:child_process';
import dns from 'node:dns';
import { once } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { syncBuiltinESMExports } from 'node:module';
import { Socket } from 'node:net';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cases, registration, suite } from './cases.mjs';

const dist = new URL('../../../original/packages/ext-web-access/dist/', import.meta.url);
const source = new URL('../../../original/packages/ext-web-access/test/extension.test.ts', import.meta.url);
const recorded = new URL('tool_cases/recorded.json', import.meta.url);
const logicalOrigin = 'http://127.0.0.1:00000';
const host = '127.0.0.1';
const [mode = '--check', rustBinary] = process.argv.slice(2);
assert(['--check', '--write', '--replay'].includes(mode));
assert.equal(Boolean(rustBinary), mode === '--replay');

if (!process.connected || process.env.FELAN_WEB_TOOL_WORKER !== '1') {
  if (!['index.js', 'boundary.js', 'pdf-service.js', '../../agent-core/dist/index.js']
    .every((name) => existsSync(new URL(name, dist)))) {
    console.error('Skipping live web-access tool parity: built ext-web-access dist is missing.');
    process.exit(0);
  }
  const root = mkdtempSync('/tmp/felan-web-tool-cases-');
  try {
    const env = {
      HOME: join(root, 'home'), FELAN_AGENT_DIR: join(root, 'agent'), TMPDIR: root, LC_ALL: 'C',
      FELAN_WEB_TOOL_WORKER: '1',
    };
    mkdirSync(env.HOME);
    mkdirSync(env.FELAN_AGENT_DIR);
    await waitForExit(fork(fileURLToPath(import.meta.url), process.argv.slice(2), {
      cwd: root, env, execArgv: [],
    }), 'TypeScript tool case worker');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
} else {
  process.disconnect();
  await replay();
}

async function waitForExit(child, name) {
  const [code, signal] = await once(child, 'exit');
  if (code !== 0) throw new Error(`${name} exited with ${signal ?? code}`);
}

async function replay() {
  const expectedNames = [...readFileSync(source, 'utf8').matchAll(/^  it\('([^']+)',/gmu)].map(([, name]) => name);
  assert.deepEqual([registration, ...cases.map(({ name }) => name)], expectedNames);
  assert.equal(new Set(cases.map(({ id }) => id)).size, cases.length);
  for (const name of ['SEARXNG_BASE_URL', 'OPENAI_API_KEY', 'EXA_API_KEY', 'BRAVE_API_KEY']) {
    assert.equal(process.env[name], undefined, `unexpected provider environment: ${name}`);
  }

  const fixtures = [];
  try {
    for (const entry of cases) fixtures.push(await listen(entry));
    guardNetwork(new Set(fixtures.map(({ port }) => port)));
    const { default: extension } = await import(new URL('index.js', dist));
    const { MAX_WEB_RESULT_BYTES } = await import(new URL('boundary.js', dist));
    const { MARKITDOWN_PDF_EVENT } = await import(new URL('pdf-service.js', dist));
    const inputs = [];
    const output = [];
    for (const { entry, origin, port, takeRequests } of fixtures) {
      const config = {
        searxngBaseUrl: origin,
        ssrf: { allowRanges: [host] },
        fetchContent: { domainPolicy: { allow: [host] } },
      };
      const calls = entry.calls.map(({ tool, args, error }) => {
        if (tool === 'web_search') assert.equal(args.provider, 'searxng');
        else assert.equal(tool, 'fetch_content');
        const urls = args.urls?.map((url) => fixtureUrl(url, origin, port));
        return { tool, args: urls ? { ...args, urls } : args, error };
      });
      const responses = [];
      for (const { tool, args, error } of calls) {
        const response = await within(entry.id, execute(extension, MARKITDOWN_PDF_EVENT, config, entry.pdf ?? [], tool, args));
        assert.equal(response.error, error, entry.id);
        if (response.ok) {
          const content = response.ok.content[0];
          const size = Buffer.byteLength(content.text);
          assert.equal(response.ok.details.outputBytes, size, entry.id);
          assert(size <= MAX_WEB_RESULT_BYTES, entry.id);
          content.text = content.text.replaceAll(origin, logicalOrigin);
          assert.equal(Buffer.byteLength(content.text), size, entry.id);
        }
        responses.push(response);
      }
      output.push({ id: entry.id, requests: takeRequests(), responses });
      inputs.push({ id: entry.id, port, config, pdf: entry.pdf ?? [], calls });
    }
    const serialized = `${JSON.stringify(output, null, 2)}\n`;
    if (mode === '--write') writeFileSync(recorded, serialized);
    else assert.equal(serialized, readFileSync(recorded, 'utf8'), 'built TypeScript tool responses differ from the recording');
    if (rustBinary) {
      const input = join(process.env.TMPDIR, 'tool-inputs.json');
      writeFileSync(input, JSON.stringify(inputs));
      await waitForExit(spawn(rustBinary, ['--ignored', '--exact', 'replay_tool_cases_child', '--nocapture'], {
        stdio: 'inherit',
        env: {
          HOME: process.env.HOME, FELAN_AGENT_DIR: process.env.FELAN_AGENT_DIR,
          TMPDIR: process.env.TMPDIR, LC_ALL: 'C', FELAN_WEB_TOOL_CASE_INPUT: input,
        },
      }), 'Rust tool case worker');
      for (const [i, fixture] of fixtures.entries()) {
        assert.deepEqual(fixture.takeRequests(), output[i].requests, fixture.entry.id);
      }
    }
    console.log(`Checked ${output.length} TypeScript web-access tool cases and ${output.reduce((n, row) => n + row.responses.length, 0)} calls.`);
  } finally {
    await Promise.all(fixtures.map(({ close }) => close()));
  }
}

function guardNetwork(ports) {
  const connect = Socket.prototype.connect;
  Socket.prototype.connect = function (...args) {
    const endpoint = Array.isArray(args[0]) ? args[0][0] : args[0];
    assert(endpoint?.host === host && ports.has(Number(endpoint.port)), 'Only fixture sockets are allowed');
    return connect.apply(this, args);
  };
  dns.lookup = dns.promises.lookup = () => { throw new Error('DNS is not allowed in tool cases'); };
  syncBuiltinESMExports();
}

function fixtureUrl(value, origin, port) {
  const url = value.replace('@origin', origin).replace('@ORIGIN', origin.toUpperCase()).replace('@port', String(port));
  let parsed;
  try { parsed = new URL(url); } catch { return url; }
  if (parsed.protocol === 'http:' || parsed.protocol === 'https:') assert.equal(parsed.origin, origin);
  return url;
}

async function listen(entry) {
  const routes = entry.routes ?? {};
  const expected = Object.entries(routes).flatMap(([path, { count = 1 }]) => Array(count).fill(`GET ${path}`)).sort();
  const requests = [];
  const waiting = new Map();
  const server = createServer((req, res) => {
    requests.push(`${req.method} ${req.url}`);
    const route = Object.hasOwn(routes, req.url) ? routes[req.url] : undefined;
    const respond = () => {
      if (!route) res.writeHead(500).end('Unexpected fixture request');
      else if (route.disconnect) req.socket.destroy();
      else res.writeHead(route.status ?? 200, { 'Content-Type': route.type }).end(route.body);
    };
    if (!entry.concurrent?.includes(req.url)) return respond();
    waiting.set(req.url, respond);
    if (waiting.size === entry.concurrent.length) {
      for (const release of waiting.values()) release();
      waiting.clear();
    }
  });
  server.listen(0, host);
  await once(server, 'listening');
  const { port } = server.address();
  assert.equal(String(port).length, 5);
  return {
    entry, port, origin: `http://${host}:${port}`,
    takeRequests() {
      const sorted = requests.splice(0).sort();
      assert.deepEqual(sorted, expected, entry.id);
      return sorted;
    },
    close() {
      server.closeAllConnections();
      return new Promise((resolve) => server.close(resolve));
    },
  };
}

async function within(label, execution) {
  let timer;
  try {
    return await Promise.race([execution, new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(`${label}: tool or conversion did not finish`)), 15_000);
    })]);
  } finally {
    clearTimeout(timer);
  }
}

async function execute(extension, pdfEvent, config, conversions, name, args) {
  const tools = new Map();
  const reports = [];
  const pdf = new Map(conversions.map((conversion) => [conversion.bytes, {
    conversion, request: Promise.withResolvers(), response: Promise.withResolvers(),
  }]));
  let listenerError;
  await extension({
    config,
    runtime: { kind: 'host', cwd: process.env.HOME, exec: () => assert.fail('Unexpected credential command') },
    registerTool: (tool) => tools.set(tool.name, tool),
    sendMessage: (...report) => reports.push(report),
    events: {
      emit(event, request) {
        try {
          assert.equal(event, pdfEvent);
          assert.equal(request.version, 1);
          assert.deepEqual(Object.keys(request).sort(), ['bytes', 'claim', 'respond', 'version']);
          assert(request.bytes instanceof Uint8Array);
          if (pdf.size === 0) return;
          const gate = pdf.get(Buffer.from(request.bytes).toString());
          assert(gate && !gate.seen && request.claim(), 'Unexpected PDF bytes or duplicate claim');
          gate.seen = true;
          request.respond(gate.response.promise);
          gate.request.resolve();
        } catch (error) {
          listenerError = error;
          for (const { request } of pdf.values()) request.resolve();
        }
      },
    },
  });
  const modelRegistry = { getAll: () => [], hasConfiguredAuth: () => false };
  const execution = tools.get(name).execute('case', args, undefined, undefined, { modelRegistry })
    .then((ok) => ({ ok }), (error) => ({ error: error.message }));
  if (pdf.size) {
    const completed = Symbol('PDF claims complete');
    const claimed = Promise.all([...pdf.values()].map(({ request }) => request.promise)).then(() => completed);
    assert.equal(await Promise.race([execution, claimed]), completed, 'Tool finished before its PDF events');
    if (listenerError) throw listenerError;
    let settled = false;
    void execution.then(() => { settled = true; });
    for (const { conversion, response } of pdf.values()) {
      await Promise.resolve();
      assert(!settled, 'Tool finished before conversion response');
      if (conversion.error) response.reject(new Error(conversion.error));
      else response.resolve({ markdown: conversion.markdown, converter: 'MarkItDown', version: '1.0.0', cacheHit: false });
    }
  }
  const result = await execution;
  if (listenerError) throw listenerError;
  assert.equal(reports.length, 0, 'Tool sent a message instead of returning its result');
  return result;
}
