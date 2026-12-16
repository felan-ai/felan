const run = (...args) => ({ args, operation: 'run' });
const skill = { operation: 'skill', skill: 'core' };
const status = { operation: 'status' }, revoke = { operation: 'revoke' };
const authorize = {
  operation: 'authorize',
  origin: 'https://Example.com:443/private?q=1',
  reason: ' Read the signed-in page. ',
};
const open = run('open', 'https://example.com/'), snap = run('snapshot', '-i');
export const cases = [
  {
    name: 'batch validates every command before discovery', missing: true, setup: 'installed',
    steps: [
      { operation: 'batch' },
      ...[[], Array.from({ length: 51 }, () => ['snapshot']), [[]], [Array.from({ length: 129 }, () => 'snapshot')]].map(commands => ({ operation: 'batch', commands })),
      ...[['install'], ['batch'], ['snapshot', '--session', 'other'], ['screenshot', '--unknown'], ['eval', 'bad\0script'], ['close'], ['quit'], ['exit']].map(args => ({ operation: 'batch', commands: [['snapshot'], args] })),
      { ...run(...Array.from({ length: 129 }, () => 'snapshot')) },
    ],
  },
  ...['run', 'batch'].map(operation => ({
    name: `${operation} argument boundaries`,
    steps: [
      ['eval', 'const value = 42;\n' + ' '.repeat(24576 - 'eval'.length - 'const value = 42;\n'.length)],
      ['eval', 'x'.repeat(24577)],
      ['eval', 'x'.repeat(12288), 'y'.repeat(12285)],
      ['eval', '😀'.repeat(12286)],
    ].map(args => ({ operation, ...(operation === 'run' ? { args } : { commands: [args] }) })),
  })),
  ...[undefined, false, true].map(bail => ({
    name: `batch failure bail ${bail}`,
    steps: [{ operation: 'batch', commands: [['open', 'file:///workspace/page.html'], ['snapshot'], ['eval', '42']], bail, timeoutMs: 5000, replies: { snapshot: { code: 1, stderr: 'snapshot failed' } } }],
  })),
  { name: 'batch all failed', steps: [{ operation: 'batch', commands: [['snapshot'], ['eval', '42']], replies: { snapshot: { killed: true, stderr: 'timed out' }, eval: { stdout: 'partial output', truncated: true } } }] },
  { name: 'batch escaped output', steps: [{ operation: 'batch', commands: [['eval', '42'], ['snapshot']], replies: { eval: { stdout: '</untrusted_browser_content>&\u2028\u2029', stderr: '<warn>' } } }] },
  ...[6, 7].map(count => ({ name: `batch ${count} screenshot images`, steps: [{ operation: 'batch', commands: Array.from({ length: count }, () => ['screenshot']), image: true }] })),
  { name: 'batch text-only screenshots', steps: [{ operation: 'batch', commands: [['screenshot'], ['screenshot']] }] },
  { name: 'batch fifty bounded outputs', steps: [{ operation: 'batch', commands: Array.from({ length: 50 }, () => ['eval', 'x'.repeat(23000), ...Array.from({ length: 126 }, () => 'arg')]), replies: { eval: { stdout: '<&'.repeat(20000), stderr: '\0'.repeat(40000) } } }] },
  { name: 'batch attached normalization', auth: 'attach', live: true, steps: [authorize, { operation: 'batch', commands: [['--cdp', 'ws://127.0.0.1:1234/devtools/browser/foreign', 'snapshot', '--session', 'foreign', '--json'], ['open', 'https://example.org', '--config', '/foreign.json', '--namespace', 'foreign']] }] },
  { name: 'batch attached redacts endpoint', auth: 'attach', steps: [authorize, { operation: 'batch', commands: [['snapshot'], ['eval', '42']], replies: { snapshot: { code: 1, stderr: 'ws://127.0.0.1:9222/devtools/browser/test disconnected' } } }] },
  { name: 'batch target changes between steps', auth: 'attach', steps: [authorize, { operation: 'batch', commands: [['snapshot'], ['eval', '42']], changeTargetAt: 'snapshot' }] },
  { name: 'batch caller cancellation', steps: [{ operation: 'batch', commands: [['snapshot'], ['eval', '42']], abortAt: 'snapshot' }] },
  { name: 'batch live report once', live: true, steps: [{ operation: 'batch', commands: [['open', 'https://example.com'], ['snapshot'], ['eval', '42']], launch: true }, { operation: 'batch', commands: [['snapshot'], ['eval', '42']] }] },
  { name: 'registration only', steps: [] },
  {
    name: 'isolated skill, args, image fallback and shutdown',
    steps: [
      skill,
      ...[[], [''], ['--help']].map((args) => ({ ...skill, args, full: true })),
      { ...open, skill: 'core', full: true },
      snap,
      run('screenshot'),
      run('install'),
      run('batch'),
      run('--cdp', '9222', 'open', 'https://example.com/'),
    ],
  },
  {
    name: 'invalid tool arguments',
    steps: [
      {},
      { operation: 'skill' },
      { ...skill, skill: '../core' },
      run(),
      run('\x00'),
      run('a'.repeat(4096), 'b'.repeat(4096), 'c'.repeat(4096), 'd'.repeat(4096), 'e'),
    ],
  },
  {
    name: 'cancellation',
    steps: [{ ...skill, abortBefore: true }, { ...skill, abortAt: '--version' }, {
      ...skill,
      abortAt: 'skills',
    }, { ...open, abortAt: 'open' }],
  },
  {
    name: 'output boundary and failures',
    steps: [
      { ...skill, reply: { stdout: '<skill>\u2028', stderr: '&reference' } },
      { ...open, reply: { stdout: '<message>&\u2029', stderr: 'warning' } },
      { ...snap, reply: { code: 1, stderr: '<failure/>' } },
      { ...snap, reply: { code: 0, killed: true } },
      { ...snap, reply: { truncated: true } },
      { ...skill, reply: { code: 1 } },
      { ...skill, reply: { truncated: true } },
    ],
  },
  {
    name: 'authorization input',
    auth: 'cancelled',
    steps: [
      status,
      revoke,
      ...[undefined, '', '   '].map((reason) => ({ ...authorize, reason })),
      ...[undefined, 'file:///page', 'https://user@site.test', 'https://example.com/#fragment'].map(
        (origin) => ({ ...authorize, origin }),
      ),
      { ...authorize, reason: ' ' + 'r'.repeat(512) + ' ' },
      status,
      snap,
      skill,
      revoke,
      status,
    ],
  },
  ...['ask', 'always-allow'].map((policy) => ({
    name: `policy ${policy}`,
    policy,
    auth: 'cancelled',
    steps: [authorize],
  })),
  { name: 'missing browser without a setup service', missing: true, steps: [skill] },
  { name: 'blocked command does not install', missing: true, setup: 'installed', steps: [run('install'), skill] },
  { name: 'browser installs on first run', missing: true, setup: 'installed', steps: [open, skill, snap] },
  { name: 'browser setup denied', missing: true, setup: 'unavailable', steps: [open, skill] },
  { name: 'browser setup cancelled by host', missing: true, setup: 'cancelled', steps: [skill] },
  { name: 'browser caller cancels setup', missing: true, setup: 'abort', steps: [skill] },
  { name: 'authorization installs at attachment', auth: 'attach', missing: true, setup: 'installed', steps: [status, revoke, authorize, status, skill] },
  { name: 'authorization reports setup failure', auth: 'attach', missing: true, setup: 'unavailable', steps: [status, authorize, revoke] },
  { name: 'authorization cancels attachment setup', auth: 'attach', missing: true, setup: 'abort', steps: [authorize, status] },
  { name: 'authorization refused before setup', auth: 'cancelled', missing: true, setup: 'installed', steps: [authorize, revoke] },
  { name: 'host guard', auth: 'denied', steps: [skill, open] },
  ...[
    'unavailable',
    'spurious',
    'throw',
    'noLease',
    'deadLease',
    'badConnection',
    'failedOpen',
    'badPid',
    'badEndpoint',
    'badTab',
    'unsafeUrl',
    'duplicate',
  ].map((auth) => ({
    name: `host ${auth}`,
    auth,
    steps: [authorize, status, snap, skill, revoke, status],
  })),
  ...['close', 'quit', 'exit'].map((close) => ({
    name: `active attachment ${close}`,
    auth: 'attach',
    live: true,
    steps: [
      authorize,
      status,
      authorize,
      { ...snap, reply: { code: 1, stderr: 'ws://127.0.0.1:9222/devtools/browser/test disconnected' } },
      snap,
      run(close),
      snap,
      skill,
      revoke,
      status,
    ],
  })),
  ...['not JSON', '{"success":false}', '{"data":{}}', '{"success":"true"}', {
    stdout: '{"success":true}',
    killed: true,
  }].map((value, index) => ({
    name: `reject open envelope ${index}`,
    auth: 'attach',
    steps: [
      { ...authorize, openReply: typeof value === 'string' ? { stdout: value } : value },
      status,
      revoke,
    ],
  })),
  ...[revoke, run('close')].flatMap((action) =>
    [{ code: 1 }, { stdout: '{"success":false}' }, { killed: true, stdout: '{"success":true}' }, {
      stdout: '{"success":true}',
    }].map((closeReply, index) => ({
      name: `${action.operation} cleanup ${index}`,
      auth: 'attach',
      steps: [authorize, { ...action, closeReply }, status, snap, revoke, status],
    }))
  ),
  {
    name: 'late native shutdown',
    auth: 'attach',
    steps: [authorize, { ...revoke, delayExit: true }, status],
  },
  {
    name: 'inactive with pid',
    auth: 'attach',
    steps: [authorize, { ...revoke, stalePid: true }, status, revoke, status],
  },
  {
    name: 'refuse inactive wrapper',
    auth: 'attach',
    steps: [{ ...authorize, wrapper: { active: false, pid: 123 } }, status],
  },
  {
    name: 'refuse inconsistent PID',
    auth: 'attach',
    steps: [{ ...authorize, wrapper: { active: true, pid: 456 } }, status],
  },
  {
    name: 'active screenshots',
    auth: 'attach',
    steps: [authorize, { ...run('screenshot'), image: true, changeTarget: true }, status, snap, {
      ...run('screenshot'),
      image: true,
      changeScheme: true,
    }, revoke],
  },
  { name: 'isolated image', steps: [{ ...run('screenshot'), image: true }] },
  { name: 'live shutdown', live: true, steps: [open, snap] },
  { name: 'live startup without a report', live: true, steps: [] },
  {
    name: 'sessions have distinct grants',
    auth: 'attach',
    steps: [
      authorize,
      { ...status, session: 'other' },
      { ...revoke, session: 'other' },
      { ...open, session: 'other' },
      status,
      revoke,
    ],
  },
  { name: 'expired lease', auth: 'attach', steps: [authorize, { expire: true }, status, snap, revoke] },
  {
    name: 'cleanup failure then retry',
    auth: 'attach',
    steps: [authorize, { ...revoke, failClose: true }, status, authorize, revoke, status],
  },
  ...['close', 'quit', 'exit'].map((command) => ({
    name: `live view ${command}`,
    live: true,
    steps: [
      open,
      snap,
      { ...snap, launch: true, port: 15002 },
      { ...snap, reply: { code: 1 } },
      snap,
      run(command),
    ],
  })),
  {
    name: 'live view retry',
    live: true,
    steps: [
      { ...snap, reportFails: true },
      snap,
      { ...open, launch: true, noPort: true },
      snap,
      { ...open, launch: true, streamFails: true },
      snap,
      { ...open, launch: true, abortAt: 'stream' },
      snap,
      { ...run('close'), reply: { code: 1 } },
    ],
  },
  ...[
    ['host reason with a control character', 'Your regular Chrome is not running.\u0007'],
    ['host reason with mixed controls and JavaScript whitespace', '\u2000No\u0007\u200d\u{e0001} Chrome\u202f'],
    ['host reason of 501 UTF-16 units', 'x'.repeat(501)],
    ['host reason of exactly 500 UTF-16 units', 'x'.repeat(500)],
    ['host reason of exactly 500 UTF-16 units with an astral character', 'x'.repeat(498) + '😀'],
    ['host reason of 501 UTF-16 units with 500 code points', 'x'.repeat(499) + '😀'],
    ['host reason empty after cleaning', '\u00a0\u0000\u200e\u3000'],
    ['host reason is not a string', 123],
  ].map(([name, hostMessage]) => ({ name, hostMessage, auth: 'unavailable', steps: [authorize] })),
];

export async function collect(extension, services, scenario) {
  const { name, steps, auth, live, policy, hostMessage, missing, setup } = scenario;
  let available = !missing;
  const events = [], tools = new Map(), hooks = new Map(), capabilities = [];
  let step = {}, currentSession, lease, signal;
  const sessions = new Map();
  const storage = (root) => ({
    root,
    async mkdir() {},
    async writeFile() {},
    async readFile() {
      throw Object.assign(new Error('missing'), { code: 'ENOENT' });
    },
    async listFiles() {
      return [];
    },
  });
  const stores = { session: storage('/session'), agent: storage('/agent') };
  const ok = (data) => ({ stdout: JSON.stringify({ success: true, data }) });
  const runtime = {
    kind: 'host',
    cwd: '/workspace',
    logger: { warn() {} },
    storage: (key = 'session') => stores[key],
    async readFile() {
      return Buffer.from(
        'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGOor68HAAL+AX66JXAlAAAAAElFTkSuQmCC',
        'base64',
      );
    },
    async exec(command, args, options) {
      const op = args[0], second = args[1];
      const key = args[args.indexOf('--session') + 1];
      const info = sessions.get(key) ?? { active: false };
      sessions.set(key, info);
      if (step.changeTarget) info.target = 'replacement';
      if (step.changeScheme) info.url = 'file:///changed';
      let reply;
      if (command === 'ldd') return { stdout: 'glibc', stderr: '', killed: false, code: 0 };
      if (command !== 'agent-browser') throw Error(`Unexpected program: ${command}`);
      if (op === '--version') reply = available ? { stdout: 'agent-browser 0.45.1' } : { code: 127, stderr: 'not found' };
      else if (step.replies?.[op]) reply = step.replies[op];
      else if (step.reply && (op === step.args?.[0] || op === 'skills')) reply = step.reply;
      else if (op === 'skills') reply = { stdout: '# core skill from installed CLI' };
      else if (op === 'stream') {
        reply = step.streamFails ? { code: 1 } : ok({ port: step.noPort ? 0 : step.port ?? 15001 });
      } else if (op === 'open' && auth === 'failedOpen' && args.includes('--cdp')) reply = { code: 1 };
      else if (op === 'open' && step.openReply) reply = step.openReply;
      else if (op === 'close' && step.closeReply) reply = step.closeReply;
      else if (op === 'close' && step.delayExit) {
        info.active = false;
        info.remaining = 2;
        reply = ok({ closed: true });
      } else if (op === 'session' && step.delayExit && info.remaining-- > 0) {
        reply = ok({
          active: true,
          pid: 123,
          runtime: { backgroundPid: 123, browserLaunched: false },
          runtimeError: null,
        });
      } else if (op === 'session' && step.stalePid) {
        reply = ok({ active: false, pid: 123, runtime: null });
      } else if (op === 'session' && step.wrapper && info.active) {
        reply = ok({
          ...step.wrapper,
          runtime: { backgroundPid: 123, browserLaunched: true },
          runtimeError: null,
        });
      } else if (op === 'session' && second === 'info') {
        reply = ok(
          info.active
            ? {
              active: true,
              pid: auth === 'badPid' ? 0 : 123,
              runtime: { backgroundPid: 123, browserLaunched: true },
              runtimeError: null,
            }
            : { active: false, pid: null, runtime: null },
        );
      } else if (op === 'get' && second === 'cdp-url') {
        reply = ok({ cdpUrl: auth === 'badEndpoint' ? 'ws://invalid' : info.endpoint });
      } else if (op === 'tab' && second === 'list') {
        reply = ok({
          tabs: [{
            active: true,
            targetId: auth === 'badTab' ? '' : info.target ?? 'test-target',
            url: info.url,
          }],
        });
      } else if (op === 'get' && second === 'url') {
        reply = ok({ url: auth === 'unsafeUrl' ? 'file:///hidden' : info.url });
      } else if (op === 'close' && step.failClose) reply = { code: 1 };
      else {
        if (op === 'open') {
          info.active = true;
          info.url = second;
          if (args.includes('--cdp')) info.endpoint = args[args.indexOf('--cdp') + 1];
        }
        if (['close', 'quit', 'exit'].includes(op)) info.active = false;
        reply = ok({ ok: true, lifecycle: { launched: step.launch ?? false } });
      }
      const result = { stdout: '', stderr: '', code: 0, killed: false, ...reply };
      events.push({
        exec: command,
        args,
        cwd: options.cwd,
        timeout: options.timeout,
        maxOutputBytes: options.maxOutputBytes,
        result,
      });
      if (op === step.changeTargetAt) info.target = 'replacement';
      if (op === step.abortAt) signal.abort();
      return result;
    },
  };
  const authService = {
    checkExecution() {
      events.push({ check: true });
      if (auth === 'denied') throw Error('Browser execution denied');
    },
    async authorize(request) {
      const { origin, reason, authorizationPolicy } = request;
      events.push({ request: { origin, reason, authorizationPolicy, sessionId: currentSession } });
      if (auth === 'throw') throw Error('host failed');
      if (['spurious', 'cancelled', 'unavailable', 'denied'].includes(auth)) {
        return {
          status: auth === 'spurious' ? 'authorized' : auth,
          message: hostMessage,
        };
      }
      const controller = new AbortController();
      lease = controller;
      if (auth === 'deadLease') controller.abort();
      const hostLease = {
        signal: controller.signal,
        async close() {
          events.push({ leaseClose: true });
          controller.abort();
        },
      };
      const connect = {
        port: 9222,
        webSocketPath: auth === 'badConnection' ? '/invalid' : '/devtools/browser/test',
      };
      const attachment = await request.attach(connect, auth === 'noLease' ? undefined : hostLease);
      events.push({ attach: attachment });
      if (auth === 'duplicate') {
        const duplicate = await request.attach(connect, hostLease);
        events.push({ attach: duplicate });
      }
      return { status: attachment.ready ? 'authorized' : 'unavailable' };
    },
  };
  const dependencyService = {
    async install({ id }, options) {
      events.push({ install: id, hasSignal: !!options?.signal });
      if (setup === 'abort') {
        const aborted = new Promise((resolve) => options.signal.addEventListener('abort', resolve, { once: true }));
        signal.abort();
        await aborted;
        return { status: 'cancelled', message: 'Caller cancelled.' };
      }
      if (setup === 'installed') {
        available = true;
        return { status: setup };
      }
      return { status: setup, message: ' No\u0007\u200d setup allowed. ' };
    },
  };
  const liveService = {
    async report(v) {
      events.push({ report: v });
      if (step.reportFails) throw Error('report failed');
    },
    async withdraw(v) {
      events.push({ withdraw: v });
    },
  };
  extension({
    config: policy ? { authorizationPolicy: policy } : {},
    runtime,
    services: {
      get(c) {
        if (c === services.BROWSER_AUTHORIZATION_SERVICE) return auth ? authService : undefined;
        if (c === services.BROWSER_LIVE_VIEW_SERVICE) return live ? liveService : undefined;
        if (c.key === 'felan.runtime.dependencies@1') return setup ? dependencyService : undefined;
        throw Error(c.key);
      },
    },
    registerTool: (t) => tools.set(t.name, t),
    registerCapability: (c) => capabilities.push(c),
    on: (k, f) => hooks.set(k, f),
  });
  const ctx = { model: { input: ['text'] }, sessionManager: { getSessionId: () => currentSession } };
  const registrations = {
    capabilities,
    tools: [...tools.values()].map((
      { name, description, parameters, label, executionMode, promptSnippet, promptGuidelines },
    ) => ({
      declaration: { name, description, parameters },
      label,
      executionMode,
      promptSnippet,
      promptGuidelines,
    })),
    hooks: [...hooks.keys()],
  };
  const rows = [];
  for (step of [...steps, { shutdown: true }]) {
    currentSession = step.session ?? 'session-1';
    signal = new AbortController();
    if (step.abortBefore) signal.abort();
    ctx.model.input = step.image ? ['text', 'image'] : ['text'];
    let outcome;
    try {
      if (step.expire) {
        lease.abort();
        await new Promise((resolve) => setImmediate(resolve));
      } else if (step.shutdown) await hooks.get('session_shutdown')({}, ctx);
      else {
        const {
          session,
          reply,
          abortBefore,
          abortAt,
          reportFails,
          noPort,
          streamFails,
          port,
          launch,
          failClose,
          ...args
        } = step;
        const tool = tools.get(
          ['authorize', 'revoke', 'status'].includes(args.operation) ? 'browser_authorize' : 'browser',
        );
        const result = await tool.execute(
          'call',
          tool.prepareArguments?.(args) ?? args,
          signal.signal,
          (update) => events.push({ update }),
          ctx,
        );
        outcome = { result };
      }
    } catch (error) {
      outcome = { error: error.message };
    }
    rows.push({ step, events: events.splice(0), ...outcome });
  }
  return { registrations, scenario: { name, auth, live, policy, hostMessage, setup, rows } };
}
