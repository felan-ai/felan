import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cleanup, isolate } from '../../../tools/session-compare/isolation.mjs';
import { drive } from '../../../tools/session-compare/driver.mjs';

const hello = on => ({ on, send: { op: 'hello', params: {
  clientVersion: '$version', protocol: 1, kind: 'headless',
  interactionKinds: ['tool_approval'], capabilities: [], target: '$target',
} } });
const status = { send: { op: 'host.status', params: {} } };
const setup = { send: { op: 'host.setup.catalog', params: {} } };
const config = { send: { op: 'config.get', params: { scope: 'global' } } };
const create = (on, reject) => ({ on, send: { op: 'sessions.create', params: { cwd: '$cwd', requirePolicy: 'acp-strict' } },
  ...(reject ? { reject } : { save: { [`session_${on}`]: 'result.sessionId' } }) });
const command = (on, op, params = {}) => ({ on, send: { op, session: `$session_${on}`, params } });
const attach = on => command(on, 'attach', { expected: '$identity' });
const prompt = (on, kind) => ({ ...command(on, 'prompt', { text: `fixture-${kind}` }), save: { [`run_${on}`]: 'result.runId' } });
const reply = on => ({ on, wait: { 'change.type': 'message.completed', 'change.message.role': 'assistant', 'change.message.content.0.type': 'text' },
  save: { [`entry_${on}`]: 'change.message.entryId' } });
const finished = on => [{ on, wait: { 'change.type': 'branch.updated', 'change.branch': `$entry_${on}` } },
  { on, wait: { 'change.type': 'run.updated', 'change.run.state': 'idle', 'change.run.id': `$run_${on}` } }];
const approval = on => ({ on, wait: { 'change.type': 'interaction.requested', 'change.interaction.request.kind': 'tool_approval',
  'change.interaction.request.toolName': 'bash' }, save: { [`interaction_${on}`]: 'change.interaction.id' } });
const decide = (on, optionId) => command(on, 'interaction.answer', { interactionId: `$interaction_${on}`, answer: { kind: 'tool_approval', optionId } });
const select = on => command(on, 'set_model', { provider: 'antigravity', id: 'gemini-fixture' });
const scenarios = {
  readiness: { steps: [hello('a'), status, setup] },
  disabled: { config: { enabled: false }, steps: [hello('a'), status, setup, create('a', 'authentication_required')] },
  offline: { offline: true, steps: [hello('a'), status, setup, create('a', 'authentication_required')] },
  discovery: { fallback: true, steps: [hello('a'), config, create('a'), attach('a'), command('a', 'close')] },
  continuation: { fallback: true, steps: [hello('a'), create('a'), attach('a'), select('a'),
    prompt('a', 'first'), reply('a'), ...finished('a'),
    prompt('a', 'second'), reply('a'), ...finished('a'), command('a', 'close')] },
  'collision-and-teardown': { fallback: true, steps: [hello('a'), create('a'), attach('a'), select('a'),
    hello('b'), create('b'), attach('b'), select('b'),
    prompt('a', 'approve'), approval('a'), prompt('b', 'reject'), approval('b'),
    decide('b', 'reject-once'), reply('b'), ...finished('b'),
    decide('a', 'allow-once'), reply('a'), ...finished('a'), command('b', 'close'), command('a', 'close')] },
};

const sh = value => "'" + value.replaceAll("'", "'\\''") + "'";
const args = process.argv.slice(2);
const only = args.find(arg => arg.startsWith('--only='))?.slice(7);
const rust = args.find(arg => arg.startsWith('--daemon-cmd='))?.slice(13);
const write = args.includes('--write');
assert(args.length === Number(Boolean(only)) + Number(Boolean(rust)) + Number(write));
assert(!write || !rust, 'Only TypeScript can write references');
if (only) assert(Object.hasOwn(scenarios, only), `Unknown scenario ${only}`);
const stub = fileURLToPath(new URL('agy.mjs', import.meta.url));
const node = realpathSync(process.execPath);

async function capture(scenario, cmd) {
  const i = isolate('jsonl', 'packaged', {
    agy: { script: `exec ${sh(node)} ${sh(stub)} "$@"` },
    node: { script: `exec ${sh(node)} "$@"` },
  });
  const art = { client: [], server: [], provider: [] };
  try {
    const resolved = execFileSync('/bin/sh', ['-c', 'command -v agy'], { env: i.env, encoding: 'utf8' }).trim();
    assert.equal(resolved, join(i.root, 'bin', 'agy'));
    if (!scenario.offline) delete i.env.PI_OFFLINE;
    const settings = { builtinExtensions: { powerline: false, memory: false, sessionTitle: false },
      extensionConfig: { antigravity: scenario.config ?? {} } };
    if (scenario.fallback) {
      writeFileSync(join(i.agent, 'models.json'), JSON.stringify({ providers: { m1: {
        baseUrl: 'http://127.0.0.1:1/v1', apiKey: 'fixture-only', api: 'openai-completions',
        models: [{ id: 'script', name: 'Script', contextWindow: 128000, maxTokens: 4096 }],
      } } }), { flag: 'wx' });
    }
    writeFileSync(join(i.agent, 'settings.json'), JSON.stringify(settings), { flag: 'wx' });
    await drive(i, cmd, scenario, art);
    const frames = art.server.map(line => JSON.parse(line));
    const observations = frames.flatMap(({ connection, frame }) => {
      const { result, change } = frame;
      if (result?.setupNeeds) return [{ setupNeeds: result.setupNeeds }];
      if (result?.dependencies) return [{ dependencies: result.dependencies.map(row => row.id) }];
      if (result?.extensions) return [{ config: result.extensions.find(row => row.id === 'antigravity') ?? null }];
      if (result?.snapshot) return [{ connection, models: result.snapshot.catalog.models.filter(model => model.provider === 'antigravity') }];
      if (frame.error) return [{ connection, error: frame.error.code }];
      if (change?.type === 'interaction.requested' && change.interaction.request.kind === 'tool_approval') {
        return [{ connection, approval: change.interaction.request.toolName }];
      }
      if (change?.type === 'message.completed' && change.message.role === 'assistant' && change.message.content[0]?.type === 'text') {
        const { provider, model, stopReason } = change.message.details.felanMessage;
        return [{ connection, provider, model, stopReason, text: change.message.content[0].text }];
      }
      return [];
    });
    const log = join(i.agent, 'agy-trace.jsonl');
    const invocations = existsSync(log) ? readFileSync(log, 'utf8').trimEnd().split('\n').map(line => JSON.parse(line)) : [];
    const retained = name => {
      const path = join(i.agent, 'antigravity', name);
      return existsSync(path) ? readdirSync(path).length : 0;
    };
    return { observations, invocations, retainedSessions: retained('sessions'), retainedEphemeral: retained('ephemeral'),
      retainedSockets: readdirSync(i.env.TMPDIR).filter(name => name.startsWith('felan-agy-')).length };
  } finally {
    await cleanup(i);
  }
}

for (const [name, scenario] of Object.entries(scenarios)) {
  if (only && only !== name) continue;
  try {
    const reference = new URL(`references/${name}.json`, import.meta.url);
    const actual = await capture(scenario, rust && realpathSync(rust));
    if (write) {
      assert.deepEqual(await capture(scenario), actual, `${name}: TypeScript did not reproduce`);
      writeFileSync(reference, JSON.stringify(actual, null, 2) + '\n', { flag: 'wx' });
      console.log(`${name} recorded twice`);
    } else {
      assert.deepEqual(actual, JSON.parse(readFileSync(reference, 'utf8')), name);
      console.log(`${name} matched`);
    }
  } catch (error) {
    console.error(error);
    process.exitCode = 1;
  }
}
