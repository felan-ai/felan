const command = (args) => ({ op: 'command', args });
const tool = (name, args) => ({ op: 'tool', name, args });
const query = (command, args) =>
  tool('codebase_memory', { command, arguments: args });
const start = { op: 'start' };
const grep = (command, output, extra = {}) => ({
  op: 'grep',
  command,
  output,
  ...extra,
});
export const cases = [
  {
    id: 'missing',
    version: '',
    steps: [start, start, command(''), command(' INSTALL '), command('help')],
  },
  { id: 'obsolete', version: '0.10.0', steps: [command('refresh')] },
  {
    id: 'installed',
    version: '',
    install: 'installed',
    steps: [command('install'), command('refresh'), start],
  },
  {
    id: 'unavailable',
    version: '',
    install: 'unavailable',
    steps: [command('install')],
  },
  {
    id: 'cancelled',
    version: '',
    install: 'cancelled',
    steps: [command('install')],
  },
  {
    id: 'remote',
    kind: 'docker',
    version: '',
    steps: [start, command('refresh')],
  },
  {
    id: 'curated',
    steps: [
      start,
      command(' REFRESH '),
      query('get_architecture', {}),
      query('drop_graph', {}),
      tool('read_symbol', { name: 'answer', max_symbol_lines: 1 }),
      tool('read_symbol', { name: 'other' }),
      tool('search_and_read_symbols', {
        query: 'answer',
        file_pattern: '*.rs',
      }),
      tool('search_code', { pattern: "owner's answer" }),
      grep('rg -n answer src', 'truncated'),
      grep('rg -n answer src', 'a:1:answer'),
      grep('rg -e "hello world"', '', { tool: 'exec_command' }),
      grep('rg answer src', '', { background: true }),
      grep('rg answer src', '', { isError: true }),
      grep('rg --unrestricted answer src', ''),
      grep('rg missing src', ''),
    ],
  },
  {
    id: 'direct',
    config: { mode: 'direct' },
    steps: [
      tool('search_graph', { query: 'x' }),
      tool('index_repository', { repo_path: ' /fixture/project ' }),
      tool('get_architecture', { project: 'unrelated' }),
    ],
  },
  {
    id: 'proxy',
    config: { mode: 'proxy' },
    steps: [
      query('search_graph', { query: 'x' }),
      query('search_graph', { extra: true }),
      query('delete_project', { project: 'ext' }),
      query('index_repository', { repo_path: ' ' }),
    ],
  },
  {
    id: 'dispatch',
    root: '/Users/example',
    config: { mode: 'proxy' },
    steps: [
      query('list_projects', {}),
      query('index_repository', {}),
      query('search_graph', { query: 'answer' }),
      query('index_repository', { repo_path: '/Users/example' }),
      query('index_status', {}),
      ...[
        ['delete_project', {}],
        ['manage_adr', {}],
        ['ingest_traces', {}],
        ['search_graph', []],
        ['search_graph', { repo_path: '/other' }],
        ['index_repository', { persistence: true }],
        ['index_repository', {
          mode: 'cross-repo-intelligence',
          target_projects: ['*'],
        }],
      ].map(([name, args]) => query(name, args)),
      { ...query('list_projects', {}), cancelled: true },
    ],
  },
  {
    id: 'refused',
    root: '/Users/example',
    steps: [
      start,
      command('refresh'),
      tool('read_symbol', { name: 'answer' }),
      tool('search_code', { pattern: 'answer' }),
      query('index_repository', { repo_path: '/fixture/approved' }),
    ],
  },
  { id: 'failure', fail: true, steps: [start, command('refresh')] },
  { id: 'no-ui', root: '/', hasUI: false, steps: [start] },
  {
    id: 'remote-ready',
    kind: 'docker',
    steps: [start, query('get_architecture', {})],
  },
  { id: 'drain', steps: [{ op: 'drain' }] },
];

export async function collect(ext, spec) {
  const files = new Map(),
    hooks = new Map(),
    commands = new Map(),
    tools = new Map();
  const ui = [],
    installs = [],
    capabilities = [],
    exchanges = [],
    probes = [],
    steps = [];
  let version = spec.version ?? '0.11.0', lifetime, releases = 0;
  const finish = (stdout, code = 0, stderr = '') => ({
    stdout,
    code,
    stderr,
    killed: false,
  });
  const cwd = spec.root ?? '/work/repo';
  function storage(scope) {
    return {
      root: `/fixture/${spec.id}/${scope}`,
      mkdir: async () => {},
      remove: async () => {},
      readFile: async (path) => {
        if (!files.has(path)) throw Error('Missing');
        return files.get(path);
      },
      writeFile: async (path, bytes) => files.set(path, bytes),
      listFiles: async () => [],
    };
  }
  let gate, reached, done;
  const runtime = {
    kind: spec.kind ?? 'host',
    cwd,
    storage,
    privateRuntime: { ensureDirectory: async (ns) => `/tmp/${ns}` },
    async exec(program, args, opts) {
      let out;
      if (args[0] === '--version') {
        out = version
          ? finish(`codebase-memory-mcp ${version}\n`)
          : finish('', 127, 'not found');
      } else if (
        program === 'git' && args.join(' ') === 'rev-parse --show-toplevel'
      ) out = finish(`${cwd}\n`);
      else throw Error(`Unexpected exec ${program} ${args.join(' ')}`);
      probes.push({
        program,
        args,
        cwd: opts.cwd,
        maxOutputBytes: opts.maxOutputBytes,
        timeout: opts.timeout,
        result: out,
      });
      return out;
    },
    async shell(command, { env, cwd, shellFlavor, maxOutputBytes, timeout }) {
      const [, name, raw] = command.match(/ cli --json '([^']+)' '(.*)'$/s) ??
        [];
      if (!name) throw Error(`Unexpected shell: ${command}`);
      const args = JSON.parse(raw.replaceAll(`'"'"'`, "'"));
      let data = { name, args };
      if (name === 'index_repository') {
        reached?.();
        if (gate) await gate;
        data = { project: 'fixture', nodes: 5 };
      }
      if (name === 'list_projects') {
        data = {
          projects: [{ name: 'fixture', root_path: cwd, size_bytes: 12 }],
        };
      }
      if (name === 'search_graph') {
        data = {
          results: [{
            name: 'answer',
            label: 'Function',
            file: 'src/lib.rs',
            qualified_name: 'lib.answer',
          }],
        };
      }
      if (name === 'get_code_snippet') {
        data = {
          source: 'fn answer() {\n    42\n}',
        };
      }
      if (name === 'search_code') {
        data = {
          results: args.pattern === 'missing'
            ? []
            : [{ path: 'src/lib.rs', line: 1 }],
        };
      }
      const result = spec.fail && name === 'index_repository'
        ? finish('', 2, 'index failed!')
        : finish(
          JSON.stringify({
            content: [{ type: 'text', text: JSON.stringify(data) }],
          }),
        );
      exchanges.push({
        command,
        env,
        cwd,
        shellFlavor,
        maxOutputBytes,
        timeout: timeout <= 1500 ? 'grep-budget' : timeout,
        result,
      });
      return result;
    },
  };
  const api = {
    runtime,
    config: spec.config ?? {},
    ui: { notify: async (msg) => ui.push(['notify', msg.level, msg.text]) },
    services: {
      get({ id: key }) {
        if (key === 'felan.runtime.lifetime') {
          return {
            register(l) {
              lifetime = l;
              return () => ++releases;
            },
          };
        }
        if (key === 'felan.runtime.dependencies' && spec.install) {
          return {
            async install({ id }) {
              installs.push(id);
              if (spec.install === 'installed') version = '0.11.0';
              return { status: spec.install, message: 'fixture setup reply' };
            },
          };
        }
      },
    },
    registerTool: (t) => tools.set(t.name, t),
    registerCapability: (c) => capabilities.push(c),
    registerCommand: (n, c) => commands.set(n, c),
    on: (n, f) => hooks.set(n, f),
  };
  const ctx = {
    hasUI: spec.hasUI !== false,
    ui: {
      setStatus: (id, text) => {
        ui.push(['status', id, text ?? null]);
        if (text === undefined) done?.();
      },
      notify: (text, level) => ui.push(['notify', level, text]),
    },
  };
  await ext(api);
  for (const step of spec.steps) {
    let result = null, error;
    try {
      switch (step.op) {
        case 'start': {
          const idle = new Promise((r) => done = r);
          hooks.get('session_start')({}, ctx);
          if (tools.size) await idle;
          done = undefined;
          break;
        }
        case 'command':
          await commands.get('codebase-memory').handler(step.args, ctx);
          break;
        case 'tool':
          result = await tools.get(step.name).execute(
            'case',
            step.args,
            step.cancelled ? AbortSignal.abort() : undefined,
          );
          break;
        case 'grep': {
          const toolName = step.tool ?? 'bash', toolCallId = 'case';
          const input = toolName === 'bash'
            ? { command: step.command, background: !!step.background }
            : { cmd: step.command };
          const call = hooks.get('tool_call')(
            { toolName, toolCallId, input },
            ctx,
          );
          const reply = await hooks.get('tool_result')({
            toolName,
            toolCallId,
            input,
            content: [{ type: 'text', text: step.output }],
            isError: !!step.isError,
          }, ctx);
          result = { call: call ?? null, content: reply?.content ?? null };
          break;
        }
        case 'drain': {
          let release;
          const starting = new Promise((r) => reached = r);
          gate = new Promise((r) => release = r);
          const before = lifetime.busy();
          hooks.get('session_start')({}, ctx);
          await starting;
          const busy = lifetime.busy();
          let settled = false;
          const draining = lifetime.settle('drain').then(() => settled = true);
          await Promise.resolve();
          const early = settled;
          release();
          await draining;
          await lifetime.dispose();
          result = { before, busy, early, after: lifetime.busy(), releases };
          break;
        }
        default:
          throw Error(`Unknown step ${step.op}`);
      }
    } catch (e) {
      error = e.message;
    }
    steps.push({ step, ...(error ? { error } : { result }) });
  }
  await hooks.get('session_shutdown')({}, ctx);
  return {
    spec: Object.fromEntries(
      Object.entries(spec).filter(([k]) => k !== 'steps'),
    ),
    capabilities,
    tools: [...tools.values()].map((
      { name, label, description, promptSnippet, parameters },
    ) => ({ name, label, description, promptSnippet, parameters })),
    hooks: [...hooks.keys()],
    commands: [...commands].map((
      [name, { description, getArgumentCompletions }],
    ) => ({ name, description, completions: !!getArgumentCompletions })),
    steps,
    ui,
    installs,
    releases,
    exchanges,
    probes,
  };
}
