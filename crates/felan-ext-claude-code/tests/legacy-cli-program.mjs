import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { appendFileSync, existsSync, mkdirSync, readFileSync, realpathSync } from 'node:fs';
import { basename, join, relative } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';
import { history } from './records.mjs';
import { cliVersion } from './legacy-cli-fixture.mjs';
import { raceCli } from './race-cli.mjs';
import { toolCli } from './tool-cli.mjs';
import { liveCli } from './live-cli.mjs';
import { recoveryCli } from './recovery-cli.mjs';

const args = process.argv.slice(2);
if (args.length === 1 && args[0] === '--version') {
  console.log(`${cliVersion} (Claude Code)`);
  process.exit(0);
}
assert(args.includes('--print'), 'Expected the stream-JSON CLI');
const value = key => args.find(arg => arg.startsWith(`${key}=`))?.slice(key.length + 1);
const mcpIndex = args.indexOf('--mcp-config');
const config = mcpIndex < 0 ? undefined : JSON.parse(args[mcpIndex + 1]).mcpServers['custom-tools'];
const caseDir = process.env.CC_RECORDER_CASE;
const script = JSON.parse(readFileSync(join(caseDir, 'script.json'), 'utf8'));
let generation = 1;
while (true) {
  try { mkdirSync(join(caseDir, `generation-${generation}`)); break; }
  catch (error) { if (error.code !== 'EEXIST') throw error; generation++; }
}
const tracePath = join(caseDir, 'trace.jsonl');
const trace = row => appendFileSync(tracePath, `${JSON.stringify({ generation, ...row })}\n`);
const resume = value('--resume');
const cwd = realpathSync(process.cwd());
const project = cwd.normalize('NFC').replace(/[^a-zA-Z0-9]/g, '-');
const seedPath = join(process.env.CLAUDE_CONFIG_DIR, 'projects', project, `${resume}.jsonl`);
const sessionId = number => `00000000-0000-4000-8000-${String(number).padStart(12, '0')}`;
const envKeys = ['ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_BASE_URL', 'FELAN_BRIDGE_TEST_ENV',
  'DISABLE_AUTO_COMPACT', 'ENABLE_CLAUDEAI_MCP_SERVERS', 'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC'];
trace({ spawn: generation, cwd: cwd === realpathSync(join(caseDir, '..')) ? '<runtime-cwd>' : basename(cwd),
  args: args.flatMap((arg, index) => index === mcpIndex + 1 && config ? [] : arg.startsWith('--resume=')
    ? [`--resume=${resume.startsWith('00000000-0000-4000-8000-') ? resume : '<rotated>'}`] : [arg]),
  ...(resume && { seeded: existsSync(seedPath) ? history(cwd, resume) : [] }),
  ...(script.mode === 'auth' && { env: Object.fromEntries(envKeys.filter(key => key in process.env).map(key => [key, process.env[key]])),
    autoMemory: JSON.parse(args[args.indexOf('--settings') + 1]).autoMemoryEnabled }),
});

const send = row => process.stdout.write(`${JSON.stringify(row)}\n`);
const ok = (id, response = {}) => send({ type: 'control_response', response: { subtype: 'success', request_id: id, response } });
const reject = (id, error) => send({ type: 'control_response', response: { subtype: 'error', request_id: id, error } });
const answer = result => send({ type: 'result', subtype: 'success', result });
const init = extra => send({ type: 'system', subtype: 'init', session_id: resume ?? sessionId(generation), ...extra });
function finish() {
  lines.close();
  process.stdin.destroy();
}
function fail(text) {
  trace({ exiting: text });
  process.stderr.write(`${text}\n`);
  process.exitCode = 1;
  finish();
}
const ended = Promise.withResolvers();
const lines = createInterface({ input: process.stdin });
let inputClosed = false;
lines.once('close', () => { inputClosed = true; ended.resolve(); });
const watchdog = setTimeout(() => fail('Fixture deadline exceeded'), 35_000);
process.on('SIGTERM', finish);

let shim, rpcLines;
const pending = new Map();
let nextId = 0;
function rpc(method, params) {
  assert(shim, `MCP unavailable: ${method}`);
  const id = ++nextId;
  const response = Promise.withResolvers();
  pending.set(id, response);
  shim.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
  return response.promise;
}
async function openMcp() {
  if (!config || shim) return;
  assert.equal(config.type, 'stdio');
  assert.equal(config.command, process.execPath);
  assert.deepEqual(config.args.slice(0, 2), ['--input-type=module', '--eval']);
  assert.equal(config.args.length, 4);
  assert.match(relative(process.env.TMPDIR, config.args[3]), /^felan-cc-mcp-[\w-]+\/\d+\.sock$/);
  shim = spawn(config.command, config.args, { stdio: ['pipe', 'pipe', 'inherit'] });
  shim.stdin.on('error', () => {});
  rpcLines = createInterface({ input: shim.stdout });
  rpcLines.on('line', line => {
    const row = JSON.parse(line);
    const result = pending.get(row.id);
    assert(result, `Unexpected MCP response: ${line}`);
    pending.delete(row.id);
    result.resolve(row.error ? { error: row.error } : row.result);
  });
  const initialized = await rpc('initialize', { protocolVersion: '2025-11-25' });
  assert.equal(initialized.serverInfo?.name, 'custom-tools');
  const { tools } = await rpc('tools/list');
  trace({ tools });
}
async function wait(key, afterEof = false) {
  trace({ gate: key });
  const release = join(caseDir, `release-${key}`);
  const deadline = performance.now() + 10_000;
  while (!existsSync(release) && performance.now() < deadline) {
    if (inputClosed && !afterEof) return false;
    await sleep(10);
  }
  assert(existsSync(release), `Missing release: ${key}`);
  return true;
}
const api = { generation, cwd, script, trace, send, init, answer, fail, rpc, wait, openMcp, ok, reject, ended: ended.promise };
let program;
switch (script.mode) {
  case 'race': program = raceCli(api); break;
  case 'tool': program = toolCli(api); break;
  case 'live': program = liveCli(api); break;
  case 'recovery': program = recoveryCli(api); break;
  case 'auth':
  case 'stream':
    program = {
      initialize: script.startupError ? () => fail(script.startupError) : undefined,
      async user() {
        if (script.exitError) { init(); fail(script.exitError); return; }
        await openMcp();
        for (const message of script.messages) send(message);
        if (!script.messages.some(message => message.type === 'result')) finish();
      },
    };
    break;
  default: throw Error(`Unknown fixture mode: ${script.mode}`);
}

let turn = 0;
lines.on('line', line => {
  const row = JSON.parse(line);
  const task = async () => {
    if (row.type === 'control_request') {
      const { request_id: id, request } = row;
      trace({ control: request });
      if (request.subtype === 'initialize') {
        if (program.initialize) return program.initialize(id, request);
        return ok(id, { models: [{ value: 'claude-haiku-4-5' }] });
      }
      if (!program.control || !await program.control(id, request)) ok(id);
    } else {
      assert.equal(row.type, 'user');
      trace({ prompt: row });
      if (row.priority === 'next') await program.steer?.(row);
      else await program.user(row, ++turn);
    }
  };
  void task().catch(error => fail(error.stack));
});

await ended.promise;
await program.close?.();
if (shim) {
  rpcLines.close();
  const exit = shim.exitCode === null && shim.signalCode === null ? once(shim, 'close') : undefined;
  shim.stdin.end();
  await exit;
}
clearTimeout(watchdog);
trace({ closed: generation });
