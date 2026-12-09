import assert from 'node:assert/strict';
import { copyFileSync, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, utimesSync, writeFileSync } from 'node:fs';
import { hostname } from 'node:os';
import { dirname, join, relative } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { cases, cleanup, daemon, isolate, scenarioDirectories, skillFixturePath } from './isolation.mjs';
import { drive } from './driver.mjs';
import { provider } from './provider.mjs';
import { webFixture } from './web-fixture.mjs';
import { memoryDirectory, memoryWriterOwner, retainedMemoryManifest, seedMemory } from './memory-fixture.mjs';
import { mcpConfig, mcpFixture } from './mcp-fixture.mjs';
import { platformFixture } from './platform-fixture.mjs';
import { fixtureMetadata } from './fixture-metadata.mjs';

const jsonl = (rows) => rows.map((r) => JSON.stringify(r) + '\n').join('');
// A stored platform request does not name the machine that recorded it. The comparison ignores the name.
const neutralHost = (rows) => JSON.parse(JSON.stringify(rows, (key, value) => key === 'name' && value === hostname() ? 'felan-host.test' : value));
function seedLegacyTranscript(i, name) {
  assert(/^[a-z0-9-]+$/.test(name));
  const data = readFileSync(join(cases, 'fixtures', name + '.jsonl'), 'utf8');
  const end = data.indexOf('\n');
  const header = JSON.parse(data.slice(0, end));
  assert.equal(header.cwd, '$cwd');
  header.cwd = i.work;
  const directory = join(i.agent, 'sessions', `--${i.work.slice(1).replaceAll('/', '-')}--`);
  mkdirSync(directory, { recursive: true, mode: 0o700 });
  const path = join(directory, name + '.jsonl');
  writeFileSync(path, JSON.stringify(header) + data.slice(end), { mode: 0o600, flag: 'wx' });
  const time = Date.parse(header.timestamp) / 1000;
  utimesSync(path, time, time);
}
function insightsReport(i) {
  const dir = join(i.agent, 'storage/agent/insights-reports');
  const html = readFileSync(join(dir, 'felan-insights.html'), 'utf8');
  assert.match(html, /<title>Felan Code Insights<\/title>/);
  const payload = html.match(/<script>window\.__FELAN_INSIGHTS_DATA__=(.*?);<\/script>/s);
  assert(payload, 'Missing insights report data');
  const { sessions, totalSessions, totalMessages, totalTokens } = JSON.parse(payload[1]);
  const markdown = readFileSync(join(dir, 'felan-insights.md'), 'utf8');
  assert(markdown.startsWith('# Felan Code Insights Report\n'));
  const counts = markdown.match(/^## Overview\n\n(- Sessions: [^\n]+\n- Messages: [^\n]+\n- Tokens: [^\n]+)$/m);
  assert(counts, 'Missing insights report counts');
  return JSON.stringify({
    sessions: sessions.map(({ id, messageCount, tokenUsage }) => ({ id, messageCount, tokenUsage })),
    totalSessions, totalMessages, totalTokens, markdownCounts: counts[1],
  }) + '\n';
}
function seedClaudeCode(i) {
  const lock = new URL('../../../packages/ext-claude-code/src/managed/agent-sdk-package-lock.json', import.meta.url);
  const dependencies = JSON.parse(readFileSync(lock, 'utf8')).packages[''].dependencies;
  const version = dependencies['@anthropic-ai/claude-agent-sdk'];
  const sdk = join(i.agent, 'storage/agent/claude-code', `agent-sdk-${version}`);
  const suffix = process.platform === 'linux' && !process.report.getReport().header.glibcVersionRuntime ? '-musl' : '';
  const platformPackage = `@anthropic-ai/claude-agent-sdk-${process.platform}-${process.arch}${suffix}`;
  for (const [name, packageVersion] of Object.entries({ ...dependencies, [platformPackage]: version })) {
    const dir = join(sdk, 'node_modules', name);
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    writeFileSync(join(dir, 'package.json'), JSON.stringify({ version: packageVersion }), { flag: 'wx' });
  }
  writeFileSync(join(sdk, 'node_modules', platformPackage, 'claude'), '', { flag: 'wx' });
  copyFileSync(join(cases, 'fixtures/claude-sdk.mjs'), join(sdk, 'felan-claude-agent-sdk.mjs'));
  const config = JSON.parse(readFileSync(i.host, 'utf8'));
  config.extensions.push({ package: '@felan-ai/ext-claude-code' });
  writeFileSync(i.host, JSON.stringify(config));
}
function seedCredential(i, scenario) {
  assert.equal(scenario.fixtureCredential, 'discretestack');
  assert(!scenario.provider?.length && !scenario.model);
  const operations = ['hello', 'host.status', 'host.setup.catalog', 'host.subscriptions',
    'host.setup.start', 'sessions.create', 'attach', 'config.get', 'set_model'];
  for (const step of scenario.steps) {
    assert(Object.keys(step).every(key => ['send', 'save', 'expect', 'reject'].includes(key)) && operations.includes(step.send?.op),
      'Credential-only fixtures cannot run prompts or other model requests');
    if (step.send.op === 'host.setup.start') assert(step.reject, 'Credential-only fixtures cannot start login');
  }
  writeFileSync(join(i.agent, 'auth.json'), JSON.stringify({
    discretestack: { type: 'api_key', key: 'synthetic-discretestack-key', env: { DISCRETESTACK_KEY_TYPE: 'provider' } },
  }), { mode: 0o600, flag: 'wx' });
  writeFileSync(join(i.agent, 'settings.json'), JSON.stringify(scenario.settings ?? {}), { mode: 0o600, flag: 'wx' });
}
export function keepCapture(root, name, files) {
  if (!root) return;
  for (const [file, text] of Object.entries(files)) {
    const path = join(root, name, file);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text);
  }
}

export async function capture(name, cmd, host = 'm1', includeFixture = false) {
  assert(/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(name));
  const paths = scenarioDirectories(host).map(dir => join(cases, dir, name + '.json')).filter(path => existsSync(path));
  assert.equal(paths.length, 1, `Expected one ${name} scenario on ${host}`);
  return captureScenario(JSON.parse(readFileSync(paths[0], 'utf8')), cmd, host, includeFixture);
}

export async function captureScenario(scenario, cmd, host, includeFixture = false) {
  const exportFormat = scenario.captureExport === true ? 'jsonl' : scenario.captureExport;
  const i = isolate(exportFormat, host, scenario.tools), art = { client: [], server: [], provider: [] };
  let p, web, mcp, platform;
  try {
    i.userHost = scenario.userHost;
    if (scenario.agentEnvironment !== undefined) {
      assert.equal(typeof scenario.agentEnvironment, 'string');
      writeFileSync(join(i.agent, '.env'), scenario.agentEnvironment, { mode: 0o600, flag: 'wx' });
    }
    for (const { scope, name, content } of scenario.skills ?? []) {
      const path = skillFixturePath(i, scope, name);
      mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
      writeFileSync(path, content, { mode: 0o600, flag: 'wx' });
    }
    if (scenario.changeHost) {
      assert(i.userHost && scenario.tools, 'User host cases require an isolated tool fixture');
      const config = JSON.parse(readFileSync(i.host, 'utf8'));
      const { removeService, wrongMajor } = scenario.changeHost;
      assert(Boolean(removeService) !== Boolean(wrongMajor), 'Change exactly one service');
      const index = config.services.findIndex(({ id }) => id === (removeService ?? wrongMajor));
      assert(index >= 0, 'Unknown service in the host fixture');
      if (removeService) config.services.splice(index, 1);
      else config.services[index].major++;
      writeFileSync(i.host, JSON.stringify(config));
    }
    for (const snapshot of scenario.savingsSnapshots ?? []) {
      assert.match(snapshot.writerId, /^[a-f0-9-]{36}$/);
      assert(Number.isSafeInteger(snapshot.sequence) && snapshot.sequence >= 1);
      const directory = join(i.agent, 'storage', 'agent', 'savings', 'v1', 'writers', snapshot.writerId);
      mkdirSync(directory, { recursive: true, mode: 0o700 });
      writeFileSync(join(directory, `${snapshot.sequence}.json`), JSON.stringify(snapshot), { mode: 0o600, flag: 'wx' });
    }
    const metadata = async () => includeFixture
      ? { 'fixture.json': JSON.stringify(await fixtureMetadata(i, scenario.startupFailure)) + '\n' }
      : {};
    if (scenario.startupFailure) {
      assert(i.userHost && !scenario.steps?.length && !scenario.provider?.length);
      const failure = await daemon(i, cmd, { startupFailure: true });
      return { 'startup-failure.json': JSON.stringify(failure, null, 2) + '\n', ...await metadata() };
    }
    if (scenario.memoryFixture) seedMemory(i.agent, i.work);
    if (scenario.claudeCode) seedClaudeCode(i);
    if (scenario.legacyTranscript) seedLegacyTranscript(i, scenario.legacyTranscript);
    for (const name of scenario.legacyTranscripts ?? []) seedLegacyTranscript(i, name);
    if (scenario.platformFixture) {
      platform = await platformFixture(scenario.platformFixture);
      i.env.FELAN_API_URL = platform.origin;
      if (scenario.platformFixture.holdFirstPublication) i.env.FELAN_DAEMON_FIXTURE_REMOTE_SECRET = '1';
    }
    if (scenario.fixtureCredential !== undefined) seedCredential(i, scenario);
    else {
      const model = platform?.proxyUrl ? { ...scenario.model, settings: { ...scenario.model?.settings, httpProxy: platform.proxyUrl } } : scenario.model;
      p = await provider(i, scenario.provider, art.provider, host, [], model);
    }
    if (scenario.mcpFixture) {
      const { mcpDiscoveryAfter } = scenario;
      if (mcpDiscoveryAfter) assert(p && ['oauth', 'oauth-denied'].includes(scenario.mcpFixture), 'The MCP discovery release requires an OAuth fixture and a scripted provider');
      writeFileSync(join(i.agent, 'mcp.json'), JSON.stringify(mcpConfig(scenario.mcpFixture)), { flag: 'wx' });
      mcp = await mcpFixture(scenario.mcpFixture, 1, mcpDiscoveryAfter && (res => p.waitForRelease(mcpDiscoveryAfter, res)));
    }
    if (scenario.webFixture) {
      const { webStartAfter } = scenario;
      if (webStartAfter) assert(p, 'The web fixture release requires a scripted provider');
      web = await webFixture(scenario.webFixture, 1, webStartAfter && (res => p.waitForRelease(webStartAfter, res)));
    }
    const fixture = await metadata();
    await drive(i, cmd, scenario, art, p, platform);
    p?.verify();
    web?.verify();
    mcp?.verify();
    const files = {
      ...fixture,
      'client-frames.jsonl': art.client.join('\n') + '\n',
      'server-frames.jsonl': art.server.join('\n') + '\n',
      'provider-requests.jsonl': jsonl(art.provider),
    };
    if (platform) {
      platform.verify();
      files['platform-http.jsonl'] = jsonl(neutralHost(platform.requests));
      files['platform-websocket.jsonl'] = jsonl(platform.frames);
    }
    if (art.output !== undefined) files['cli-output.jsonl'] = art.output;
    if (scenario.captureInsightsReport) files['insights-report.json'] = insightsReport(i);
    if (exportFormat) {
      assert.equal(realpathSync(i.exportPath), i.exportPath);
      files[`exports/session.${exportFormat}`] = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true })
        .decode(readFileSync(i.exportPath));
    }
    const entries = readdirSync(i.agent, { recursive: true, withFileTypes: true }).filter((e) => e.isFile()).map((e) =>
      join(e.parentPath, e.name)
    );
    const databases = entries.filter((e) => e.endsWith('/daemon-control/control.sqlite'));
    assert.equal(databases.length, 1);
    const db = new DatabaseSync(databases[0], { readOnly: true });
    const tables = Object.create(null);
    try {
      for (const { name } of db.prepare("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name").all()) {
        tables[name] = db.prepare('SELECT * FROM "' + name.replaceAll('"', '""') + '" ORDER BY rowid').all();
      }
    } finally {
      db.close();
    }
    files['control-store.json'] = JSON.stringify(tables, null, 2) + '\n';
    const managed = tables.sessions.map(({ data }) => JSON.parse(data).piPath);
    const transcripts = new Map();
    for (const entry of entries.filter((e) => e.endsWith('.jsonl') && (e.startsWith(join(i.agent, 'sessions') + '/') || managed.includes(e)))) {
      const data = readFileSync(entry, 'utf8');
      if (JSON.parse(data.split('\n')[0] || 'null')?.type === 'session') transcripts.set(entry, data);
    }
    assert.equal(
      transcripts.size,
      scenario.transcriptCount ?? 1,
      `Transcript count differs: ${[...transcripts.keys()].map((e) => relative(i.agent, e)).join(', ')}`,
    );
    const paths = [...new Set([...managed.filter(path => transcripts.has(path)), ...[...transcripts.keys()].sort()])];
    paths.forEach((path, index) => { files[`transcripts/${index + 1}.jsonl`] = transcripts.get(path); });
    files['transcripts/paths.json'] = JSON.stringify(paths.map((path) => relative(i.agent, path))) + '\n';
    if (scenario.captureMemory || scenario.captureMemoryRun) {
      const project = memoryDirectory(i.agent, i.work);
      const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
      const captureWiki = (directory, artifact) => {
        assert.equal(realpathSync(directory), directory);
        for (const entry of readdirSync(directory, { recursive: true, withFileTypes: true })) {
          if (entry.isDirectory()) continue;
          assert(entry.isFile() && entry.name.endsWith('.md'));
          const path = join(entry.parentPath, entry.name);
          files[`${artifact}/${relative(directory, path)}`] = decoder.decode(readFileSync(path));
        }
      };
      captureWiki(join(project, 'current'), 'memory/current');
      if (scenario.captureMemory) {
        for (const [index, path] of paths.entries()) {
          const id = JSON.parse(transcripts.get(path).split('\n', 1)[0]).id;
          assert(/^[a-z0-9-]+$/.test(id));
          captureWiki(join(i.agent, 'storage/sessions', id, '.memory'), `memory/projection/${index + 1}`);
        }
      }
      if (scenario.captureMemoryRun) {
        const manifest = retainedMemoryManifest(project);
        assert(manifest, 'Expected a retained memory manifest');
        const sessionFile = JSON.parse(manifest).sessionFile;
        assert(paths.some(path => relative(i.agent, path) === `sessions/memory/${sessionFile}`),
          'The retained manifest must name a captured memory transcript');
        files['memory/run/manifest.json'] = manifest;
        if (scenario.captureMemoryLocks) {
          assert(art.memoryLockOwner, 'Expected a writer owner captured before the crash');
          assert.equal(memoryWriterOwner(project), art.memoryLockOwner, 'Memory writer ownership changed after restart');
          const locks = Object.fromEntries(['writer.lock', 'writer.gate.lock'].map(name => {
            const directory = join(project, name);
            assert(lstatSync(directory).isDirectory(), `Expected retained ${name}`);
            return [name, readdirSync(directory).sort()];
          }));
          files['memory/run/locks.json'] = JSON.stringify(locks) + '\n';
        }
      }
    }
    return files;
  } finally {
    web?.close();
    mcp?.close();
    p?.close();
    try { await platform?.close(); } finally { await cleanup(i); }
  }
}
