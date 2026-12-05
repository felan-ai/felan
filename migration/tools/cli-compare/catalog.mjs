import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const app = fileURLToPath(new URL('../../app-cases', import.meta.url));
const scenarios = fileURLToPath(new URL('../../session-cases', import.meta.url));
const starter = '@runtime@';
const head = (mode, ...args) => ['--daemon-runtime', starter, '--mode', mode, ...args];
const daemon = (...args) => ['daemon', ...args, '--daemon-runtime', starter];
const reply = (text = 'A violet bicycle.') => ({ startDelay: 100, parts: [{ text }] });
const answer = { steps: [{ args: head('text', 'Say hello.') }], provider: [reply()] };
const call = (mode, args, stdin) => ({
  steps: [{ args: head(mode, ...args), ...(stdin === undefined ? {} : { stdin }) }], provider: [reply()],
});
const reject = (mode, ...args) => ({ steps: [{ args: head(mode, ...args) }] });
const tool = (mode, name, args) => ({
  steps: [{ args: head(mode, `Call ${name}.`) }],
  provider: [{ startDelay: 100, parts: [{ tool: name, id: `call_${name}`, args }], finish: 'tool_calls' }, reply()],
});
const running = (...steps) => ({ steps: [{ args: daemon('start') }, ...steps.map(args => ({ args }))] });
const single = (...args) => ({ steps: [{ args }] });
const savings = (...args) => ({ ...single('savings', ...args), savings: true });
const continueFixture = 'insights-blue';
const seeded = (mode, ...args) => ({ ...call(mode, [...args, 'What else do you remember?']), legacy: 'default' });
const cancel = (mode, signal) => ({
  steps: [{ args: head(mode, 'Wait for cancellation.'), signal }],
  provider: [{ startDelay: 100, parts: [{ after: 'never', text: 'Not delivered.' }] }],
});
const twoModels = { extraModels: [{ id: 'alternate-20251101', name: 'Alternate old' }, { id: 'alternate', name: 'Alternate' }] };
const repeated = JSON.parse(readFileSync(join(scenarios, 'scenarios/s09.json'), 'utf8'));

export const attached = {
  'text-argv': answer,
  'text-stdin-piped': call('text', ['Say hello.'], 'stdin should not replace argv\n'),
  'text-stdin-empty': call('text', ['Say hello.'], ''),
  'text-unicode': call('text', ['Please greet 🎨', 'in Bulgarian.']),
  'text-positional-delimiter': call('text', ['--', '--help', '--version']),
  'text-empty-prompt': call('text', ['']),
  'json-argv': { ...call('json', [repeated.steps[0].cli]), provider: repeated.provider },
  'json-stdin-piped': call('json', ['Say hello.'], '{"ignored":true}\n'),
  'json-stdin-empty': call('json', ['Say hello.'], ''),
  'json-unicode': { ...call('json', ['здравей 🐈']), provider: [reply('Здравей 🐈.\nSecond line.')] },
  'json-empty-prompt': call('json', ['']),
  'text-stdin-without-argv': { steps: [{ args: head('text'), stdin: 'Only stdin\n' }] },
  'json-stdin-without-argv': { steps: [{ args: head('json'), stdin: 'Only stdin\n' }] },
  'text-read-tool': tool('text', 'read', { path: 'fixture.txt' }),
  'json-read-tool': tool('json', 'read', { path: 'fixture.txt' }),
  'text-ask-user': tool('text', 'ask_user', { question: 'Which color?' }),
  'json-ask-user': tool('json', 'ask_user', { question: 'Which color?' }),
  'text-cancel-sigint': cancel('text', 'SIGINT'),
  'json-cancel-sigterm': cancel('json', 'SIGTERM'),
  'json-cancel-sighup': cancel('json', 'SIGHUP'),
  'text-provider-error': { ...answer, provider: [{ error: 'The scripted model refused the request.' }] },
  'json-provider-error': { ...call('json', ['Say hello.']), provider: [{ error: 'The scripted model refused the request.' }] },
  'model-exact': call('text', ['--model', 'script', 'Say hello.']),
  'model-qualified': call('json', ['--model', 'M1/SCRIPT', 'Say hello.']),
  'model-provider': call('text', ['--provider', 'M1', '--model', 'm1/script', 'Say hello.']),
  'model-partial-alias': { ...call('text', ['--model', 'alt', 'Say hello.']), model: twoModels },
  'model-unknown': reject('text', '--model', 'no-such-model', 'Say hello.'),
  'model-unknown-provider': reject('json', '--provider', 'unknown', '--model', 'script', 'Say hello.'),
  'model-ambiguous': { ...reject('json', '--model', 'script', 'Say hello.'), model: { extraProviders: { violet: { api: 'openai-completions', models: [{ id: 'script' }] } } } },
  'model-no-models': { ...reject('text', '--model', 'script', 'Say hello.'), noModels: true },
  'thinking-suffix': call('text', ['--model', 'script:low', 'Say hello.']),
  'thinking-explicit': call('json', ['--thinking', 'max', 'Say hello.']),
  'thinking-override': call('text', ['--model', 'script:high', '--thinking', 'off', 'Say hello.']),
  'session-id': seeded('text', '--session', continueFixture),
  'session-id-json': seeded('json', '--session', continueFixture),
  'session-custom-dir': { ...seeded('text', '--session', continueFixture, '--session-dir', '@runtime@/other-sessions'), legacy: 'custom' },
  'session-missing-id': reject('text', '--session', 'unregistered', 'Say hello.'),
  'session-continue-default': seeded('text', '--continue'),
  'session-continue-short': seeded('json', '-c'),
  'session-continue-empty': call('text', ['--continue', 'Say hello.']),
  'session-resume-headless': reject('json', '-r', 'Say hello.'),
  'extension-relative-headless': reject('text', '-e', './local.mjs', 'Say hello.'),
  'extension-home-headless': reject('json', '--extension', '~/local.mjs', 'Say hello.'),
  'config-presentation-headless': reject('json', '--powerline-padding', '2', 'Say hello.'),
  'config-extension-boolean': { prewalk: true, ...call('text', ['--prewalk-restore-planner', 'Say hello.']) },
  'config-extension-negated': { prewalk: true, ...call('text', ['--no-prewalk-restore-planner', 'Say hello.']) },
  'config-extension-enum': { prewalk: true, ...call('json', ['--prewalk-entry-approval=allow', 'Say hello.']) },
  'config-extension-string': { prewalk: true, ...call('text', ['--prewalk-target-model', 'm1/script', '--verbose', 'Say hello.']) },
  'config-resumed-session': { prewalk: true, legacy: 'default', ...reject('text', '--session', continueFixture, '--prewalk-restore-planner=false', 'Say hello.') },
  'daemon-status-absent-default': single(...daemon()),
  'daemon-status-absent-json': single(...daemon('status', '--json')),
  'daemon-status-ready': running(daemon('status')),
  'daemon-status-ready-json': running(daemon('status', '--json')),
  'daemon-status-needs-provider': { ...running(daemon('status')), noModels: true },
  'daemon-start-explicit-host': single(...daemon('start', '--host-config', '@agent@/host.json')),
  'daemon-start-already-running': running(daemon('start')),
  'daemon-stop-absent': single(...daemon('stop')),
  'daemon-stop-running': running(daemon('stop')),
  'daemon-stop-force': running(daemon('stop', '--force')),
  'daemon-restart-absent': single(...daemon('restart')),
  'daemon-restart-running': running(daemon('restart')),
  'daemon-restart-force': running(daemon('restart', '--force')),
  'daemon-logs-absent': single(...daemon('logs')),
  'daemon-logs-running': running(daemon('logs')),
  'daemon-foreground-ready': { steps: [{ args: daemon('foreground'), terminalActions: [{ when: ': ready', signal: 'SIGINT' }] }] },
  'daemon-foreground-invalid-host': single(...daemon('foreground', '--host-config', 'missing-host.json')),
  'daemon-help': single(...daemon('-h')),
  'daemon-invalid-action': single(...daemon('statsu')),
  'daemon-invalid-force': single(...daemon('status', '--force')),
  'daemon-invalid-json': single(...daemon('start', '--json')),
  'daemon-invalid-option': single(...daemon('logs', '--bogus')),
  'daemon-invalid-host-option': single(...daemon('start', '--host-config')),
  'daemon-build-mismatch-text': { ...running(daemon('status')), mismatch: true },
  'daemon-build-mismatch-json': { ...running(daemon('status', '--json')), mismatch: true },
  'daemon-blocked-status': { ...running(daemon('status')), blocked: true },
  'daemon-blocked-stop': { ...running(daemon('stop')), blocked: true },
  'tui-dependency-defer': { steps: [{ args: daemon('start') }, {
    args: ['--daemon-runtime', starter, '--verbose'], terminal: true, terminalActions: [
      { when: 'Escape decides later.', send: '\u001b' },
      { when: 'Daemon 0.', signal: 'SIGTERM' },
    ],
  }] },
  'tui-dependency-confirm-decline': { steps: [{ args: daemon('start') }, {
    args: ['--daemon-runtime', starter], terminal: true, terminalActions: [
      { when: 'Escape decides later.', send: '\r' },
      { when: 'Apply extension changes?', send: '\u001b' },
      { when: 'get the job done', signal: 'SIGTERM' },
    ],
  }] },
  'tui-resume-picker-cancel': { legacy: 'default', steps: [{ args: daemon('start') }, {
    args: ['--daemon-runtime', starter, '--resume'], terminal: true, terminalActions: [
      { when: 'Escape decides later.', send: '\u001b' },
      { when: 'Resume Session', send: '\u001b' },
    ],
  }] },
  'tui-extension-local': { extension: true, steps: [{ args: daemon('start') }, {
    args: ['--daemon-runtime', starter, '-e', './fixture-extension.mjs', '--verbose'], terminal: true, terminalActions: [
      { when: 'Escape decides later.', send: '\u001b' },
      { when: 'Daemon 0.', signal: 'SIGTERM' },
    ],
  }] },
  'savings-text-all': savings(),
  'savings-json-all': savings('--format', 'json'),
  'savings-text-project': savings('--project', '--format', 'text'),
  'savings-json-project': savings('--project', '--format', 'json'),
  'savings-text-session': savings('--session', 'insights-blue'),
  'savings-json-session': savings('--session', 'insights-blue', '--format', 'json'),
  'savings-text-daily': savings('--daily'),
  'savings-json-daily': savings('--daily', '--format', 'json'),
  'savings-text-monthly': savings('--monthly'),
  'savings-json-monthly': savings('--monthly', '--format', 'json'),
  'savings-json-empty-session': savings('--session', 'missing', '--format', 'json'),
  'savings-conflicting-scope': single('savings', '--project', '--session', 'insights-blue'),
  'update-linked-install': single('update'),
  'update-json-without-check': single('update', '--json'),
  'update-unknown-option': single('update', '--check', '--bogus'),
  'update-duplicate-check': single('update', '--check', '--check'),
  'update-duplicate-json': single('update', '--check', '--json', '--json'),
  'update-help-is-not-an-option': single('update', '--help'),
  'update-positional-value': single('update', 'latest'),
  'acp-help': single('acp', '--help'),
  'acp-login-help': single('acp', 'login', '-h'),
};

export function originalCases() {
  return readdirSync(app).filter(file => file.endsWith('.toml')).sort().map(file => {
    const source = readFileSync(join(app, file), 'utf8');
    const match = /^bin\.name = "cli-reviewed-cases"\nargs = (\[.*\])\nstatus\.code = (\d+)\nfs\.sandbox = true\s*$/u.exec(source);
    assert(match, `Unsupported case manifest: ${file}`);
    const name = file.slice(0, -5);
    const args = JSON.parse(match[1]);
    assert(args.every(arg => typeof arg === 'string'));
    return [name, single(...args), {
      'stdout': readFileSync(join(app, `${name}.stdout`), 'utf8'),
      'stderr': readFileSync(join(app, `${name}.stderr`), 'utf8').replaceAll('/tmp/[..]/run', '<fixture>/rt'),
      'exit.json': JSON.stringify({ code: Number(match[2]), signal: null }) + '\n',
      'client.jsonl': '', 'provider.jsonl': '',
    }];
  });
}
