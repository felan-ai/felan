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
      'addinitscript',
      'removeinitscript',
      'connect',
      'autoconnect',
      'skills',
    ]
  ) add([name, 'list']);
  for (
    const opt
      of '--profile --state --restore --restore-save --session-name --restore-check-url --restore-check-text --restore-check-fn --restore-check-unknown --cdp --auto-connect --autoconnect --session --namespace --idle-timeout --json --content-boundaries --max-output --config --allowed-domains --action-policy --confirm-actions --confirm-interactive --allow-file-access --pin-tab --no-pin-tab --no-auto-dialog --no-webmcp --executable-path --extension --init-script --enable --args --provider -p --engine --plugins --plugin'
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
      of '--headers --proxy --proxy-bypass --user-agent --device --color-scheme --download-path --screenshot-dir --screenshot-quality --screenshot-format --ca-cert --model'
        .split(' ')
  ) {
    for (const tail of [[opt], [opt, ''], [opt, '--unknown'], [`${opt}=value`], [opt, 'value']]) {
      add(['open', 'https://example.com', ...tail]);
    }
  }
  for (
    const args of [
      ['open'],
      ['open', 'https://example.com', '--headed'],
      ['eval', 'document.title'],
      ['wait', '--fn', 'window.ready'],
      ['cookies', 'get'],
      ['storage', 'local', 'get'],
      ['tab', 'list'],
      ['network', 'requests'],
      ['console'],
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
      ['--no-such'],
    ]
  ) add(['screenshot', ...tail]);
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
    attached: capture(() => policy.normalizeAttachedBrowserCommand(args)),
    ...(args[0] === 'screenshot'
      ? { screenshot: capture(() => policy.inspectScreenshotArguments(args)) }
      : {}),
  }));
}
