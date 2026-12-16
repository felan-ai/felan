import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

if (process.versions.node !== '22.23.4') throw new Error('Use Node 22.23.4 to record the original CLI.');
const root = mkdtempSync('/tmp/felan-c2-record-');
const runtime = join(root, 'runtime');
const home = join(root, 'home');
const agent = join(runtime, 'agent');
const out = fileURLToPath(new URL('./recordings/', import.meta.url));
function record(file, value) {
  writeFileSync(join(out, file), `${JSON.stringify(value, null, 2)}\n`);
}
try {
  for (const dir of [runtime, home, agent, join(root, 'tmp')]) mkdirSync(dir, { mode: 0o700 });
  Object.assign(process.env, { HOME: home, FELAN_AGENT_DIR: agent, PI_CODING_AGENT_DIR: agent,
    TMPDIR: join(root, 'tmp'), PI_OFFLINE: '1', PI_SKIP_VERSION_CHECK: '1', FELAN_SKIP_VERSION_CHECK: '1' });
  const { runCli } = await import('../../original/apps/felan/dist/cli-main.js');
  const { cliConfigOptions } = await import('../../original/apps/felan/dist/cli-config.js');
  const config = await cliConfigOptions();
  record('config.json', config.map(({ name, extensionId, field, configField: { type, values, description }, presentation = false }) =>
    ({ name, extensionId, field, type, values, description, presentation })));
  if (process.argv.includes('--show-validators')) {
    for (const option of config) if (option.configField.validate) console.log(option.name, String(option.configField.validate));
  }
  async function run(args) {
    const stdout = [];
    const stderr = [];
    const exit = await runCli(args, { writeOutput: s => stdout.push(s), writeError: s => stderr.push(s),
      launch: () => { throw new Error('Recorder does not launch a TUI'); },
      launchHeadless: () => { throw new Error('Recorder does not launch a headless client'); },
      launchAcp: () => { throw new Error('Recorder does not serve ACP'); },
      launchAcpLogin: () => { throw new Error('Recorder does not start ACP login'); },
      launchVoice: () => { throw new Error('Recorder does not start Voice'); },
      launchDaemon: () => { throw new Error('Recorder does not start a daemon'); },
      update: () => { throw new Error('Recorder does not update'); } });
    return { exit, stdout, stderr };
  }
  record('diagnostics.json', (await run(['--daemon-runtime', runtime, '--diagnostics'])).stdout);
  const args = [ ['voice', '--help'], ['voice', '-h'], ['voice', '--unknown'],
    ['voice', '--background', '--background'], ['voice', '--call', '--call'], ['voice', '--focus'],
    ['voice', '--focus', '-x'], ['voice', '--daemon-runtime', 'relative'], ['voic', '--help'],
    ['--help'], ['--version', '--junk'], ['--diagnostics'], ['--no-powerline-padding'],
    ['--mode', 'xml'], ['--model', 'test'], ['--session-dir', 'dir'], ['--thinking', 'médium'],
    ['--mode', 'json'], ['--mode', 'text', '--resume'], ['--mode', 'text', '--provider', 'test'],
    ['--mode', 'text', '--powerline-auto-wrap', 'hello'], ['--ask-user-overlay-toggle-key', 'alt++o'],
    ['--powerline-padding=4097'], ['--powerline-padding=1e999'], ['--fusion-participants=['],
    ['--codex-priority', 'invalid'], ['--extension', 'https://example.invalid/x'],
    ['deamon', 'stop', '--force'], ['svings', '--monthly'], ['upadte'], ['--continue', '--session', 'id'],
    ['--resume', '--session', 'id'], ['--mode', 'text', '--extension', 'a', 'prompt'],
    ['acp', '--help'], ['acp', 'login', '-h'], ['acp', '--daemon-runtime', 'relative'],
    ['update', '--json'], ['update', '--check', '--check'],
    ['savings', '--help'], ['savings', '-h'], ['savings', '--project', '--session', 'id'] ];
  const cases = [];
  for (const item of args) cases.push({ args: item, ...await run(item) });
  record('arguments.json', cases);
  const launchCases = [
    ['--mode', 'text', '--provider', 'm1', '--model', 'script:low', '--thinking', 'max', '--continue', 'first', '--', '--help'],
    ['--mode', 'json', '--session', 'one', '--session-dir', 'other', '--no-prewalk-restore-planner', ''],
    ['--daemon-runtime', '/tmp/isolated/runtime', '--resume', '-e', '/tmp/isolated/local.mjs', '--verbose', '--tasks-display-mode=inline', '--', 'raw'],
    ['--session', 'chosen', '--session-dir', '/tmp/isolated/sessions', '--powerline-padding', '2', '--prewalk-restore-planner=false'],
    ['acp', '--daemon-runtime', '/tmp/isolated/runtime'],
    ['acp', 'login'],
  ];
  const launches = [];
  for (const args of launchCases) {
    let launch;
    function capture(kind, options) {
      launch = { kind, options };
      return 0;
    }
    function captureAcp(kind, { daemonRuntime }) {
      return capture(kind, { daemonRuntime });
    }
    const exit = await runCli(args, { writeError: message => { throw new Error(message); },
      launch: options => capture('tui', options), launchHeadless: options => capture('headless', options),
      launchAcp: options => captureAcp('acp', options), launchAcpLogin: options => captureAcp('login', options) });
    launches.push({ args, exit, ...launch });
  }
  record('launches.json', launches);

  const { resolveHeadlessModel } = await import('../../original/apps/felan/dist/headless.js');
  const models = [
    { provider: 'm1', id: 'script', label: 'Script' },
    { provider: 'm1', id: 'alternate-20251101', label: 'Alternate old' },
    { provider: 'm1', id: 'alternate', label: 'Alternate' },
    { provider: 'm1', id: 'real:max', label: 'Exact suffix' },
    { provider: 'violet', id: 'script', label: 'Script duplicate' },
    { provider: 'violet', id: 'тест', label: 'Български' },
  ];
  const modelInputs = [
    { model: 'SCRIPT' }, { model: 'M1/SCRIPT' }, { provider: 'm1', model: 'Script' },
    { provider: 'M1', model: 'm1/scr:low:max' }, { model: 'alt' }, { model: 'ALTernate old' },
    { model: 'real:max' }, { model: 'missing' }, { provider: 'missing', model: 'script' },
    { model: 'script:invalid' }, { model: 'БЪЛГАРСКИ' }, { model: 'script', empty: true },
  ];
  record('model-resolution.json', { models, cases: modelInputs.map(({ empty, ...options }) => {
    try { return { options, empty, result: resolveHeadlessModel(options, empty ? [] : models) }; }
    catch (error) { return { options, empty, error: error.message }; }
  }) });

  const { sanitizeAcpErrorMessage } = await import('../../original/apps/felan/dist/acp/session-updates.js');
  record('errors.json', [ '   ', 'Request \n interrupted', 'Error: password=fixture-only-value',
    'provider URL: https://fixture-user:fixture-pass@example.invalid/run?token=test#hash',
    'response: 400: {"message":"Model refused the request.","code":"context_length_exceeded"}',
    'cookie: fixture-only-value\nheader: harmless', 'a'.repeat(4080) + '🎨'.repeat(10) ]
    .map(input => ({ input, expected: sanitizeAcpErrorMessage(input) })));

  const { runLocalSavingsCli } = await import('../../original/apps/felan/dist/savings-command.js');
  const writer = 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa';
  const second = 'bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb';
  const broken = 'cccccccc-cccc-cccc-cccc-cccccccccccc';
  const day = '2022-01-03';
  const bucket = { day, projectKey: 'fixture-proj', sessionId: 'fixture-session', producerId: 'fixture',
    category: 'other', basis: { kind: 'estimated-baseline', method: 'fixture' }, calls: 1,
    baseline: { priceSource: 'producer-reported', costUsd: 0.125 }, actual: { priceSource: 'producer-reported', costUsd: 0 } };
  const printOnly = { ...bucket, day: '2022-01-04', projectKey: 'other', sessionId: 'other',
    baseline: { priceSource: 'unavailable', tokens: { input: 5 } } };
  const generation = (writerId, sequence, buckets) => JSON.stringify({ version: 1, writerId, sequence, updatedAt: `${day}T00:00:00Z`, buckets });
  const files = {
    [`${writer}/1.json`]: generation(writer, 1, [bucket, printOnly]),
    [`${writer}/2.json`]: '{',
    [`${second}/1.json`]: generation(second, 1, [bucket]),
    [`${broken}/1.json`]: '{}',
  };
  for (const [file, contents] of Object.entries(files)) {
    const path = join(agent, 'storage/agent/savings/v1/writers', file);
    mkdirSync(path.slice(0, path.lastIndexOf('/')), { recursive: true, mode: 0o700 });
    writeFileSync(path, contents, { flag: 'wx', mode: 0o600 });
  }
  const savings = [];
  for (const [format, query] of [ ['text', { scope: 'all' }], ['json', { scope: 'all' }],
    ['text', { scope: 'project', projectKey: 'fixture-proj' }], ['json', { scope: 'session', sessionId: 'fixture-session' }],
    ['json', { scope: 'session', sessionId: 'missing' }], ['text', { scope: 'all', from: '2022-01-04', to: '2022-01-04' }] ]) {
    const stdout = [];
    await runLocalSavingsCli({ agentDir: agent, cwd: home, projectKey: 'fixture-proj', format,
      query: { ...query, ...(query.from ? { from: new Date(query.from), to: new Date(query.to) } : {}) }, writeOutput: s => stdout.push(s) });
    savings.push({ format, query, stdout });
  }
  record('savings.json', { files, cases: savings });

} finally {
  rmSync(root, { recursive: true, force: true });
}
