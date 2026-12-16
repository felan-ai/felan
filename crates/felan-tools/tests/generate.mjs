import {
  cp,
  mkdir,
  mkdtemp,
  readFile,
  realpath,
  rm,
  symlink,
  writeFile,
} from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { crc32, deflateSync } from 'node:zlib';
import { offlineEnvironment } from '../../../migration/tools/offline-environment.mjs';

const tmp = await realpath(await mkdtemp('/tmp/felan-tools-'));
try {
  const cwd = join(tmp, 'workspace');
  Object.assign(process.env, offlineEnvironment(tmp, { path: process.env.PATH }));
  process.env.PI_OFFLINE = '1';
  process.env.HOME = join(tmp, 'home');
  process.env.FELAN_AGENT_DIR = join(tmp, 'agent');
  process.env.PI_CODING_AGENT_DIR = process.env.FELAN_AGENT_DIR;
  globalThis.fetch = async () => { throw Error('Unexpected network request'); };
  await mkdir(process.env.HOME);
  await mkdir(process.env.FELAN_AGENT_DIR);
  await mkdir(join(tmp, 'session'));
  const { HostAgentRuntime } = await import(
    '../../../original/packages/agent-core/dist/host-agent-runtime.js'
  );
  const { createRuntimeCodingTools } = await import(
    '../../../original/packages/agent-core/dist/tools.js'
  );
  const runtime = new HostAgentRuntime(cwd, {
    sessionStorageRoot: join(tmp, 'session'),
    agentStorageRoot: join(tmp, 'agent'),
  });
  const tools = createRuntimeCodingTools(runtime).filter((t) =>
    t.name !== 'bash'
  );
  const save = (path, data) =>
    writeFile(
      new URL(path, import.meta.url),
      JSON.stringify(data, null, 2) + '\n',
    );
  await save(
    '../src/definitions.json',
    tools.map((
      {
        name,
        description,
        parameters,
        constrainedSampling,
        outputSchema,
        promptSnippet,
        promptGuidelines,
      },
    ) => ({
      name,
      description,
      parameters,
      constrainedSampling,
      outputSchema,
      promptSnippet,
      promptGuidelines,
    })),
  );
  const tree = [];
  const file = (path, text, repeat = 1) => tree.push({ path, text, repeat });
  const binary = (path, bytes) =>
    tree.push({ path, base64: Buffer.from(bytes).toString('base64') });
  file('notes', 'one\ntwo\nthree\n');
  file('empty', '');
  file('images/.keep', '');
  file('docs/éclair.txt', '👾 abc\r\nZoo\n');
  file('docs/z.txt', 'some');
  file('docs/.hidden', 'dot');
  file('docs/Alpha.txt', 'apple\nAPPLE\npear\n');
  file('docs/Capture d’écran 9.40.10\u202fPM.png', 'narrow');
  file('docs/Capture d’écran.txt', 'curly');
  file('docs/Capture 9.40.10\u202fPM.png', 'narrow');
  file('docs/a space', 'space');
  file('nested/node_modules/index.txt', 'ignored');
  file('.git/config', 'ignored');
  file('binary-lines', '🦊\n', 2004);
  file('long', 'λ', 25601);
  file('long2', 'λ'.repeat(260) + '\n', 130);
  file('multi', 'A\r\nB\rC\nD');
  file('fuzzy', '\ufeffＸY  \r\n“wide” space 萬  \r\nuntouched  \n');
  file('docs/🦊.txt', 'astral');
  file('dup', 'a\na\n');
  file(
    'regions',
    Array.from({ length: 180 }, (_, i) => 'line ' + i).join('\n'),
  );
  binary('raw', [0xff, 0x0, 0x0a, 0x80]);
  binary('images/bad.gif', [71, 73, 70, 0]);
  function png(width, height, textured = false) {
    function chunk(type, data) {
      const body = Buffer.concat([Buffer.from(type), data]);
      const length = Buffer.alloc(4), crc = Buffer.alloc(4);
      length.writeUInt32BE(data.length);
      crc.writeUInt32BE(crc32(body));
      return Buffer.concat([length, body, crc]);
    }
    const ihdr = Buffer.alloc(13);
    ihdr.writeUInt32BE(width);
    ihdr.writeUInt32BE(height, 4);
    ihdr[8] = 8;
    ihdr[9] = 6;
    const pixels = Buffer.alloc((width * 4 + 1) * height);
    if (textured) {
      for (let y = 0; y < height; y++) {
        for (let x = 0; x < width; x++) {
          pixels.writeUInt32BE(
            ((x * 360449 + y * 65539) * 256 + 255) >>> 0,
            y * (width * 4 + 1) + x * 4 + 1,
          );
        }
      }
    }
    return Buffer.concat([
      Buffer.from('89504e470d0a1a0a', 'hex'),
      chunk('IHDR', ihdr),
      chunk('IDAT', deflateSync(pixels)),
      chunk('IEND', Buffer.alloc(0)),
    ]);
  }
  const { loadPhoton } = await import(
    '../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/utils/photon.js'
  );
  const photon = await loadPhoton();
  const pixels = photon.PhotonImage.new_from_byteslice(png(12, 6, true));
  try {
    binary('images/test.webp', pixels.get_bytes_webp());
    const jpeg = Buffer.from(pixels.get_bytes_jpeg(85));
    const exif = Buffer.from(
      'ffe1002245786966000049492a0008000000010012010300010000000600000000000000',
      'hex',
    );
    binary(
      'images/oriented.jpg',
      Buffer.concat([jpeg.subarray(0, 2), exif, jpeg.subarray(2)]),
    );
  } finally {
    pixels.free();
  }
  binary('images/tie.png', png(9, 8));
  binary(
    'images/valid.gif',
    Buffer.from(
      'R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7',
      'base64',
    ),
  );
  binary('images/colors.png', png(128, 64, true));
  binary('images/small.png', png(2, 2));
  binary('images/wide.png', png(2200, 4));
  const bmp = Buffer.alloc(58);
  bmp.write('BM');
  bmp.writeUInt32LE(58, 2);
  bmp.writeUInt32LE(54, 10);
  bmp.writeUInt32LE(40, 14);
  bmp.writeInt32LE(1, 18);
  bmp.writeInt32LE(1, 22);
  bmp.writeUInt16LE(1, 26);
  bmp.writeUInt16LE(24, 28);
  bmp[54] = 255;
  binary('images/one.bmp', bmp);
  for (const f of tree) {
    const p = join(tmp, 'seed', f.path);
    await mkdir(dirname(p), { recursive: true });
    await writeFile(
      p,
      'text' in f ? f.text.repeat(f.repeat) : Buffer.from(f.base64, 'base64'),
    );
  }
  await mkdir(join(tmp, 'seed/empty-dir'));
  const cases = [];
  async function run(steps, watch = [], concurrent = false, longNames = 0) {
    await cp(join(tmp, 'seed'), cwd, { recursive: true });
    await symlink('notes', join(cwd, 'alias'));
    await symlink('loop', join(cwd, 'loop'));
    if (longNames) {
      await mkdir(join(cwd, 'longnames'));
      for (let i = 0; i < longNames; i++) {
        await writeFile(
          join(cwd, 'longnames', String(i).padStart(3, '0') + 'x'.repeat(232)),
          '',
        );
      }
    }
    async function call([name, input, opts = {}]) {
      const t = tools.find((t) => t.name === name);
      const prepared = t.prepareArguments?.(structuredClone(input)) ?? input;
      try {
        const signal = opts.aborted ? AbortSignal.abort() : undefined;
        const args = JSON.parse(
          JSON.stringify(prepared).replaceAll('$ROOT', cwd),
        );
        const result = await t.execute('id', args, signal, undefined, {
          cwd,
          model: opts.model,
        });
        return { prepared, result };
      } catch (e) {
        return {
          prepared,
          error: e.message.replaceAll(cwd, '$ROOT').replaceAll(tmp, '$TMP'),
        };
      }
    }
    const outputs = concurrent ? await Promise.all(steps.map(call)) : [];
    if (!concurrent) { for (const s of steps) outputs.push(await call(s)); }
    const after = {};
    for (const name of watch) {
      after[name] = (await readFile(join(cwd, name))).toString('base64');
    }
    cases.push({ steps, concurrent, longNames, outputs, after });
    await rm(cwd, { recursive: true });
  }
  for (
    const [path, opts] of [
      ['notes', {}],
      ['empty', {}],
      ['notes', { offset: 2, limit: 1 }],
      ['notes', { offset: 0, limit: 0 }],
      ['notes', { limit: -1 }],
      ['notes', { offset: 1.75, limit: 1 }],
      ['notes', { offset: 6 }],
      ['binary-lines', {}],
      ['long', {}],
      ['long2', {}],
      ['docs/éclair.txt', {}],
      ["docs/Capture d'écran.txt", {}],
      ['docs/Capture 9.40.10 PM.png', {}],
      ['@docs/a\u00a0space', {}],
      ['file://$ROOT/notes', {}],
      ['raw', {}],
      ['missing', {}],
      ['../outside', {}],
      ['docs', {}],
      ['images/bad.gif', {}],
      ['images/wide.png', {}],
      ['images/small.png', {}],
      ['images/one.bmp', {}],
    ]
  ) await run([['read', { path, ...opts }]]);
  await run([['read', { path: 'images/small.png' }, {
    model: { id: 'text', input: ['text'] },
  }]]);
  for (
    const args of [
      { path: 'docs' },
      { path: 'docs', limit: 2 },
      { path: 'docs', limit: 0 },
      { limit: -1 },
      { limit: 1.5 },
      { path: 'empty-dir' },
      { path: 'notes' },
      { path: 'missing' },
    ]
  ) await run([['ls', args]]);
  for (
    const args of [
      { pattern: '**/*.txt' },
      { pattern: '*.txt' },
      { pattern: '**', path: 'docs', limit: 2 },
      { pattern: '**', limit: 0 },
      { pattern: '?.txt', path: 'docs' },
      { pattern: '**', path: 'missing' },
    ]
  ) await run([['find', args]]);
  for (
    const args of [
      { pattern: 'APPLE', path: 'docs/Alpha.txt', ignoreCase: true },
      { pattern: 'apple', path: 'docs', glob: '*.txt', limit: 1, context: 1 },
      { pattern: 'NO', path: 'notes' },
      { pattern: 'a.', literal: true, path: 'notes' },
      { pattern: '(', path: 'notes' },
      { pattern: 'x', path: 'missing' },
      { pattern: '.', path: 'notes', limit: -1 },
      { pattern: 'λ', path: 'long2', limit: 2 },
    ]
  ) await run([['grep', args]]);
  for (
    const [path, edits] of [
      ['notes', [['two', 'new\nnext']]],
      ['multi', [['B', 'b\n2'], ['D', 'd\nend']]],
      ['fuzzy', [['"wide" space', 'wide']]],
      ['regions', [['line 142', 'x'], ['line 119', 'y'], ['line 23', 'A']]],
      ['notes', [['two', 'xx'], ['two\nthree', 'yy']]],
      ['dup', [['a', 'b']]],
      ['notes', [['', 'x']]],
      ['notes', [['two', 'two']]],
      ['missing', [['a', 'b']]],
      ['notes', []],
      ['notes', [['one', 'A'], ['missing', 'B']]],
      ['notes', [['one\ntwo\nthree\n', '']]],
      ['notes', [['three\n', 'three']]],
    ]
  ) {
    await run([['edit', {
      path,
      edits: edits.map(([oldText, newText]) => ({ oldText, newText })),
    }]], path === 'missing' ? [] : [path]);
  }
  for (
    const args of [{ path: 'notes', oldText: 'two', newText: 'two2' }, {
      path: 'notes',
      edits: '{"oldText":"two","newText":"X"}',
    }, {
      path: 'notes',
      edits: { oldText: 'one', newText: 'I' },
      oldText: 'three',
      newText: 'III',
    }]
  ) await run([['edit', args]], ['notes']);
  await run([['write', { path: 'new/sub/file', content: '\ufeffhi\r\n' }]], [
    'new/sub/file',
  ]);
  await run([['write', { path: 'notes', content: 'first' }], ['edit', {
    path: 'alias',
    oldText: 'first',
    newText: 'second',
  }], ['edit', { path: 'notes', oldText: 'second', newText: 'last' }]], [
    'notes',
  ], true);
  for (
    const [n, p] of [
      ['read', { path: 'notes' }],
      ['find', { pattern: '*' }],
      ['ls', {}],
      ['edit', { path: 'notes', oldText: 'one', newText: 'bad' }],
      ['write', { path: 'notes', content: 'bad' }],
    ]
  ) await run([[n, p, { aborted: true }]], ['notes']);
  for (
    const path of [
      'file://$ROOT/%80',
      'file://$ROOT/%',
      'file://$ROOT/%2F',
      'notes/../notes',
      './alias',
      '@@notes',
    ]
  ) await run([['read', { path }]]);
  await run([['read', { path: 'long', offset: 1.5 }]]);
  await run([['write', { path: 'notes/child', content: 'no' }], ['write', {
    path: 'loop',
    content: 'no',
  }]]);
  await run(
    [['ls', { path: 'longnames', limit: 230 }], ['find', {
      pattern: '*',
      path: 'longnames',
      limit: 230,
    }]],
    [],
    false,
    235,
  );
  await run([['read', { path: 'images/small.png' }, {
    model: {
      id: 'tiny',
      input: ['image'],
      inputLimits: { images: { resize: { maxWidth: 1, maxHeight: 1 } } },
    },
  }]]);
  await run([['read', { path: 'images/small.png' }, {
    model: {
      id: 'tiny',
      input: ['image'],
      inputLimits: { images: { resize: { maxBytes: 8 } } },
    },
  }]]);
  await run([['read', { path: 'images/colors.png' }, {
    model: {
      id: 'tiny',
      input: ['image'],
      inputLimits: { images: { resize: { maxWidth: 100, maxHeight: 40 } } },
    },
  }]]);
  await run([['read', { path: 'images/one.bmp' }, {
    model: {
      id: 'tiny',
      input: ['image'],
      inputLimits: { images: { resize: { maxBytes: 1 } } },
    },
  }]]);
  await run([['read', { path: 'images/tie.png' }, {
    model: {
      id: 'tiny',
      input: ['image'],
      inputLimits: { images: { resize: { maxWidth: 8 } } },
    },
  }]]);
  await run([['read', { path: 'images/valid.gif' }]]);
  await run([['read', { path: 'images/test.webp' }], ['read', {
    path: 'images/oriented.jpg',
  }], ['read', { path: 'images/oriented.jpg' }, {
    model: {
      id: 'tiny',
      input: ['image'],
      inputLimits: { images: { resize: { maxHeight: 4 } } },
    },
  }]]);
  await run([['write', { path: 'docs', content: 'no' }], ['write', {
    path: '../outside',
    content: 'no',
  }]]);
  await run([['grep', { pattern: '.', path: 'notes' }, { aborted: true }]]);
  await run([['write', { path: 'seams', content: 'A\rB\nC\r\nD' }], ['edit', {
    path: 'seams',
    oldText: 'B',
    newText: '',
  }]], ['seams']);
  await run([['write', { path: 'bad\0path', content: 'no' }], ['read', {
    path: 'bad\0path',
  }], ['edit', { path: 'bad\'\0"path', oldText: 'a', newText: 'b' }]]);
  let seed = 341;
  function pick(n) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return seed % n;
  }
  for (let i = 0; i < 36; i++) {
    const path = 'diff',
      lines = () =>
        Array.from(
          { length: 1 + pick(24) },
          () => ['a', 'b', 'c', 'd', 'β', 'e', 'f'][pick(7)],
        ).join('\n') + (pick(3) ? '' : '\n');
    const oldText = lines(), newText = lines();
    await run([['write', { path, content: oldText }], ['edit', {
      path,
      oldText,
      newText,
    }]], [path]);
  }
  await run(
    [['edit', { path: 'notes', oldText: 'one', newText: 'bad' }, {
      aborted: true,
    }], ['edit', { path: 'alias', oldText: 'one', newText: 'first' }]],
    ['notes'],
    true,
  );
  const { withFileMutationQueue } = await import(
    '../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/tools/file-mutation-queue.js'
  );
  const { getPathComparisonKey } = await import(
    '../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/utils/paths.js'
  );
  const events = [];
  const start = Promise.withResolvers(), resume = Promise.withResolvers();
  const target = join(tmp, 'target'), alias = join(tmp, 'alias');
  await writeFile(target, '');
  await symlink(target, alias);
  const cancel = new AbortController();
  const first = withFileMutationQueue(target, async () => {
    events.push('entered');
    start.resolve();
    await resume.promise;
    await writeFile(target, 'settled');
    events.push('settled');
    if (cancel.signal.aborted) throw new Error('Operation aborted');
  }).catch((e) => e.message);
  await start.promise;
  cancel.abort();
  const second = withFileMutationQueue(
    alias,
    async () => events.push('alias read ' + await readFile(alias, 'utf8')),
  );
  await withFileMutationQueue(
    join(tmp, 'independent'),
    async () => events.push('independent'),
  );
  resume.resolve();
  await second;
  await save('./queue.json', { events, error: await first });
  async function recordMissing(windows) {
    const root = join(tmp, windows ? 'windows-queue' : 'unix-queue');
    await mkdir(root);
    const target = join(root, 'Äntwort.txt');
    const alternate = join(root, 'äNTWORT.TXT');
    const events = [];
    const start = Promise.withResolvers(), resume = Promise.withResolvers();
    const first = withFileMutationQueue(target, async () => {
      events.push('entered');
      start.resolve();
      await resume.promise;
      events.push('first write');
      await writeFile(target, 'first');
    });
    let second;
    try {
      await Promise.race([start.promise, first]);
      second = withFileMutationQueue(alternate, async () => {
        events.push('second write');
        // Keep the writes on one file even when the recording runs on a case-sensitive volume.
        await writeFile(target, 'second');
      });
      if (!windows) await second;
      await withFileMutationQueue(
        join(root, 'independent'),
        async () => events.push('independent'),
      );
      resume.resolve();
      await Promise.all([first, second]);
      return { events, content: await readFile(target, 'utf8') };
    } finally {
      resume.resolve();
      await Promise.allSettled([first, second]);
    }
  }
  const platform = Object.getOwnPropertyDescriptor(process, 'platform');
  try {
    Object.defineProperty(process, 'platform', { value: 'linux' });
    const caseSensitive = await recordMissing(false);
    Object.defineProperty(process, 'platform', { value: 'win32' });
    const canonicalWindows = [
      [String.raw`\\?\C:\Some\Äntwort.txt`, 'C:/Some/Äntwort.txt'],
      [String.raw`\\?\UNC\Server\Share\Äntwort.txt`, '//Server/Share/Äntwort.txt'],
    ].map(([verbatim, ordinary]) => ({ verbatim, ordinary, key: getPathComparisonKey(ordinary) }));
    await save('./queue-missing.json', {
      caseSensitive,
      windows: await recordMissing(true),
      canonicalWindows,
    });
  } finally {
    Object.defineProperty(process, 'platform', platform);
  }
  await save('./oracle.json', { tree, cases });
  console.log(
    `Recorded ${tools.length} definitions and ${cases.length} cases.`,
  );
} finally {
  await rm(tmp, { recursive: true, force: true });
}
