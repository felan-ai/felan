export function policies(policy) {
  const values = [];
  const add = (args) => values.push(args);
  for (
    const name of [
      'CONNECT',
      ' Connect',
      'connect ',
      'get url',
      'Snapshot',
      'snapshot\n',
      '',
      '--headed',
      'open\0',
      'install',
      'upgrade',
      'doctor',
      'mcp',
      'chat',
      'stream',
      'dashboard',
      'plugin',
      'plugins',
      'batch',
      'confirm',
      'deny',
      'webmcp',
      'state',
      'auth',
      'profile',
      'profiles',
      'restore',
      'session',
      'config',
      'poppy',
      'flow',
      'addinitscript',
      'removeinitscript',
      'connect',
      'autoconnect',
      'skills',
    ]
  ) add([name, 'list']);
  for (
    const opt
      of '--profile --state --restore --restore-save --session-name --restore-check-url --restore-check-text --restore-check-fn --restore-check-unknown --cdp --cdp-headers --capabilities --no-auto-connect --auto-connect --autoconnect --session --namespace --idle-timeout --json --content-boundaries --max-output --config --allowed-domains --action-policy --confirm-actions --confirm-interactive --allow-file-access --pin-tab --no-pin-tab --no-auto-dialog --no-webmcp --executable-path --extension --enable --args --provider -p --engine --plugins --plugin --authorizer --capture --max-sessions'
        .split(' ')
  ) {
    for (const tail of [[opt, 'value'], [`${opt}=value`]]) {
      for (const head of [['open', 'https://example.com'], ['fill', '@e1']]) {
        add([...head, ...tail]);
      }
    }
    add([opt, 'snapshot']);
    add([opt, 'name', 'snapshot']);
  }
  for (
    const opt
      of '--headers --proxy --proxy-bypass --user-agent --device --color-scheme --download-path --screenshot-dir --screenshot-quality --screenshot-format --ca-cert --model --input-mode --smooth-scrolling --init-script'
        .split(' ')
  ) {
    for (const tail of [[opt], [opt, ''], [opt, '--unknown'], [`${opt}=value`], [opt, 'value']]) {
      add(['open', 'https://example.com', ...tail]);
    }
    add([opt, 'value', 'snapshot']);
    add(['snapshot', opt]);
  }
  for (const subcommand of ['save', 'load', 'list', 'show', 'rename', 'clear', 'clean', 'unknown', 'SAVE', '']) {
    add(subcommand ? ['state', subcommand, '/workspace/state.json'] : ['state']);
  }
  for (const subcommand of ['save', 'load']) {
    add(['state', subcommand]);
    add(['state', subcommand, '/workspace/state.json', '--session', 'other']);
  }
  for (const command of [
    'autoconnect', 'config', 'dblclick', 'device', 'dialog', 'doctor', 'exit', 'flow', 'frame',
    'install', 'poppy', 'quit', 'swipe', 'tab', 'tap', 'upgrade',
  ]) {
    add(['--session', command]);
    add(['--restore', command, 'snapshot']);
    add(['--restore', 'saved', command]);
  }
  for (const opt of ['--auto-connect', '--autoconnect', '--no-auto-connect']) {
    for (const value of ['true', 'false']) {
      add([opt, value, 'snapshot']);
      add(['snapshot', opt, value]);
    }
  }
  for (const opt of ['--cdp-headers', '--capabilities', '--capture', '--max-sessions']) {
    for (const value of ['', '--unknown']) add([opt, value, 'snapshot']);
    add(['snapshot', opt]);
    add(['snapshot', opt, 'value']);
  }
  for (const opt of ['--init-script', '--authorizer']) {
    for (const tail of [[opt, '/workspace/init.js'], [`${opt}=/workspace/init.js`]]) {
      add(['open', 'https://example.com', ...tail]);
      add(['screenshot', ...tail]);
    }
  }
  for (
    const args of [
      ['open'],
      ['open', 'https://example.com', '--headed'],
      ['eval', 'document.title'],
      ['eval', '(() => {\n  const value = 40;\n  return value + 2;\n})()'],
      ['eval', '1'],
      ['wait', '--fn', 'window.ready'],
      ['cookies', 'get'],
      ['cookies'],
      ['storage', 'local', 'get'],
      ['tab', 'list'],
      ['network', 'requests'],
      ['console'],
      ['errors'],
      ['set', 'viewport', '1200', '800'],
      ['fill', '@e1', 'state auth --profile=Default'],
      ['fill', '@e1', ''],
      ['fill', '@e1', 'value\0'],
      ['fill', '@e1', '--', 'literal'],
      [
        '--session',
        'other',
        '--cdp=ws://127.0.0.1:1/devtools/browser/other',
        'fill',
        '@e1',
        'literal --profile',
        '--json',
        '--namespace=other',
      ],
      ['eval', 'document.title --session literal'],
      ['--session', 'other', '--auto-connect', 'snapshot', '--json', '--pin-tab', '-i'],
      ['get', 'cdp-url'],
      ['--headed', '--user-agent', 'ua', 'snapshot'],
      ['removeinitscript', 'script-id'],
      ['fill', '@e1', '--init-script', 'value'],
      ['fill', '@e1', '--init-script=value'],
      ['--init-script', 'snapshot'],
      ['--init-script', 'name', 'snapshot'],
      ['--init-script', '/workspace/init.js', 'snapshot'],
      ['--capture', 'flow', 'snapshot'],
      ['--capture=flow', 'snapshot'],
      ['snapshot', '--capture', 'flow'],
      ['--capture', 'flow'],
      ['--session', 'flow', 'snapshot'],
      [
        '--cdp-headers', '{"Header":"value"}', '--capabilities={}', '--no-auto-connect',
        '--capture', 'flow', '--max-sessions', '1', 'snapshot',
      ],
    ]
  ) add(args);
  for (const c of ['close', 'quit', 'exit']) {
    for (const opt of ['--all', '--all=true', '-a']) add([c, opt]);
  }
  for (
    const tail of [
      [],
      ['@e1'],
      ['#main'],
      ['.hidden.png'],
      ['#a[href="/"]', '--full'],
      ['--annotate', 'false'],
      ['--headed', 'false', '--hide-scrollbars', 'true'],
      ['--screenshot-quality', '80', '--screenshot-dir', '/tmp'],
      ['--input-mode', 'human', '--smooth-scrolling', 'false'],
      ['--use-system-ca', '--observe', '--relaunch'],
      ['--screenshot-format', 'jpeg'],
      ['--screenshot-format', 'bmp'],
      ['./custom.png'],
      ['../custom.png'],
      ['/workspace/custom.png'],
      ['C:\\images\\custom.png'],
      ['@e1', '/workspace/custom.png', '--full'],
      ['-f', '-f'],
      ['--annotate=true'],
      ['-1', 'a', 'b'],
      ['--screenshot-quality', '-1'],
      ['--screenshot-quality', 'foo'],
      ['--screenshot-quality', '101'],
      ['--screenshot-quality'],
      ['--screenshot-format=jpeg'],
      ['--screenshot-format', 'webp'],
      ['@e1', 'path.png', 'extra'],
      ['--no-such'],
    ]
  ) add(['screenshot', ...tail]);
  for (const opt of ['--input-mode', '--smooth-scrolling', '--init-script']) {
    for (const tail of [[opt], [opt, ''], [opt, '--unknown'], [`${opt}=value`], [opt, 'value']]) {
      add(['screenshot', ...tail]);
    }
  }
  for (const opt of ['--use-system-ca', '--observe', '--relaunch']) {
    for (const tail of [[opt], [opt, 'true'], [opt, 'false'], [`${opt}=true`], [opt, opt]]) {
      add(['screenshot', ...tail]);
    }
  }
  const capture = (f) => {
    try {
      return { value: f() };
    } catch (e) {
      return { error: e.message };
    }
  };
  return values.map((args) => ({
    args,
    public: capture(() => policy.validateBrowserCommand(args)),
    attachedValidation: capture(() => policy.validateBrowserCommand(args, { attached: true })),
    attached: capture(() => policy.normalizeAttachedBrowserCommand(args)),
    ...(args[0] === 'screenshot'
      ? { screenshot: capture(() => policy.inspectScreenshotArguments(args)) }
      : {}),
  }));
}
