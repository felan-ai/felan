const command = (args) => ({ op: 'command', args });
const complete = (prefix) => ({ op: 'completion', prefix });
const call = (toolName, input, toolCallId = toolName, model) => ({ op: 'tool_call', toolName, toolCallId, input, model });
const update = (toolName, toolCallId, partialResult) => ({ op: 'tool_execution_update', toolName, toolCallId, partialResult });
const start = (toolCallId, cmd) => ({ op: 'tool_execution_start', toolName: 'exec_command', toolCallId, args: { cmd } });
const end = (toolName, toolCallId, result, isError = false) => ({ op: 'tool_execution_end', toolName, toolCallId, result, isError });
const text = (value) => [{ type: 'text', text: value }];
const result = (toolName, input, value, details, toolCallId = toolName, isError = false) => ({ op: 'tool_result', toolName, toolCallId, input, content: text(value), details, isError });
const bash = (cmd, extra) => call('bash', { command: cmd, ...extra });
const codex = (cmd, id, model) => call('exec_command', { cmd }, id, model);
const poll = (id, value) => result('write_stdin', { session_id: id }, `Chunk ID: poll01\nOutput:\n${value}`, { exit_code: 0, output: value });
const startup = { op: 'session_start' };
const shutdown = { op: 'session_shutdown' };
const before = { op: 'before_agent_start' };
const agentEnd = { op: 'agent_end' };
const oldTestOutput = 'HEAD\n' + 'middle\n'.repeat(280) + 'TAIL';
const activeSavings = (calls, input, output) => ({ summary: { total_commands: calls, total_input: input, total_output: output, total_saved: input - output } });
const cheap = { provider: 'openai', id: 'cheap' };
const expensive = { provider: 'openai', id: 'expensive' };

export const cases = [
  { id: 'rewrite', steps: [startup, bash('git status'), codex('pnpm test'), bash('git status', { background: true }), bash('git status', { tty: true }), bash('rtk git status'), bash('   '), bash('denied'), bash('denied'), shutdown] },
  { id: 'rewrite-notice', config: { showRewriteNotifications: true }, steps: [startup, bash('git status'), shutdown] },
  { id: 'managed', managed: true, steps: [startup, bash('git status'), bash('X=1 rtk git status'), command('show'), shutdown] },
  { id: 'suggest', config: { mode: 'suggest' }, steps: [startup, codex('git status'), codex('git status'), startup, codex('git status'), shutdown] },
  { id: 'missing', version: '', steps: [startup, bash('git status'), codex('git status'), before, command('verify'), command('show'), shutdown] },
  { id: 'host-install-pending', version: '', hostSetup: true, steps: [startup, before, bash('git status'), shutdown] },
  { id: 'host-install-succeeds', version: '', hostSetup: true, steps: [startup, before, bash('git status'), { ...bash('git status'), hostSetup: 'ready' }, before, shutdown] },
  { id: 'host-install-fails', version: '', hostSetup: true, steps: [startup, { ...before, hostSetup: 'failed' }, bash('git status'), before, shutdown] },
  { id: 'guard-disabled', version: '', config: { guardWhenRtkMissing: false }, steps: [startup, before, bash('git status'), shutdown] },
  { id: 'disabled', config: { enabled: false }, steps: [startup, before, bash('git status'), update('bash', 'bash', { content: text('\x1b[mx') }), result('bash', { command: 'pnpm test' }, '2 passed'), shutdown] },
  { id: 'prompt', config: { readCompaction: true, sourceFiltering: 'minimal', sourceCodeFilteringEnabled: true }, steps: [startup, before, { ...before, usePrevious: true }, shutdown] },
  { id: 'prompt-no-loss', config: { readCompaction: true, sourceFiltering: 'minimal', sourceCodeFilteringEnabled: true, truncate: false }, steps: [startup, before, shutdown] },
  { id: 'commands', steps: [complete(''), complete(' V'), complete('help '), complete('install'), command(''), command(' HELP '), command('show'), command('stats'), command('clear-stats'), command('verify'), command('show'), command('install'), shutdown] },
  { id: 'install', version: '', installs: ['installed'], steps: [complete(''), complete('i'), command('verify'), command('install'), command('show'), bash('git status'), shutdown] },
  { id: 'rejected-install', version: '', installs: ['error', 'cancelled', 'unavailable'], steps: [command('install'), command('install'), command('install'), shutdown] },
  { id: 'codex-results', steps: [startup,
    result('exec_command', { cmd: 'pnpm test' }, 'Chunk ID: abc123\nWall time: 0.1 seconds\nProcess running with session ID 4242\nOutput:\n2 passed', { session_id: 4242, output: '2 passed' }),
    agentEnd, poll(4242, '3 passed'), poll(4242, '4 passed'), shutdown] },
  { id: 'stream-and-abort', steps: [startup, start('aborted-exec', 'pnpm test'),
    update('exec_command', 'aborted-exec', { content: text('\x1b[31merror\x1b[0m'), details: { session_id: 7070 } }),
    end('exec_command', 'aborted-exec', { content: text('\x1b[31mexec_command aborted\x1b[0m') }, true), agentEnd, poll(7070, '5 passed'), shutdown] },
  { id: 'unchanged-savings', savings: true, config: { readCompaction: true }, steps: [
    ...[['bash', { command: 'echo output' }], ['exec_command', { cmd: 'echo output' }], ['write_stdin', { session_id: 4242 }], ['read', { path: 'src/file.ts' }], ['grep', { pattern: 'output' }]].map(([tool, input]) => result(tool, input, 'unchanged output')),
    result('bash', { command: 'echo output' }, '\x1b[mx'), shutdown] },
  { id: 'recovery-and-savings', savings: true, config: { truncateMaxChars: 1000 }, steps: [result('bash', { command: 'echo output' }, oldTestOutput), result('bash', { command: 'pnpm test' }, '2 passed', null), shutdown] },
  { id: 'recovery-failed', refuseWrite: true, config: { truncateMaxChars: 1000 }, steps: [result('bash', { command: 'echo output' }, oldTestOutput), result('bash', { command: 'pnpm test' }, '2 passed'), shutdown] },
  { id: 'gain-one', savings: true, gain: activeSavings(1, 100, 25), steps: [startup, bash('git status'), result('bash', { command: 'git status' }, 'filtered status'), shutdown] },
  { id: 'gain-combined', savings: true, gain: activeSavings(2, 100, 40), steps: [startup, bash('git status'), bash('git diff'), shutdown] },
  { id: 'gain-model-shards', savings: true, gain: activeSavings(1, 10, 5), steps: [startup, call('bash', { command: 'git status' }, 'one', cheap), call('bash', { command: 'git diff' }, 'two', expensive), shutdown] },
  { id: 'gain-codex', savings: true, gain: activeSavings(1, 80, 20), steps: [startup, codex('pnpm test', 'exec-1', cheap), start('exec-1', 'pnpm test'), update('exec_command', 'exec-1', { details: { session_id: 4242 } }),
    result('exec_command', { cmd: 'pnpm test' }, 'Process running with session ID 4242\nOutput:\nprogress', { session_id: 4242, output: 'progress' }, 'exec-1'),
    poll(4242, 'complete'), poll(4242, 'complete again'), shutdown] },
];
