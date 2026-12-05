import { createHash } from 'node:crypto';
import { crc32, deflateSync } from 'node:zlib';
function widePng() {
  const u32 = (n) => {
    const b = Buffer.alloc(4);
    b.writeUInt32BE(n);
    return b;
  };
  const chunk = (tag, bytes) => {
    const body = Buffer.concat([Buffer.from(tag), bytes]);
    return Buffer.concat([u32(bytes.length), body, u32(crc32(body))]);
  };
  return Buffer.concat([
    Buffer.from('89504e470d0a1a0a', 'hex'),
    chunk('IHDR', Buffer.concat([u32(3000), u32(60), Buffer.from([8, 2, 0, 0, 0])])),
    chunk('IDAT', deflateSync(Buffer.alloc(9001 * 60))),
    chunk('IEND', Buffer.alloc(0)),
  ]).toString('base64');
}
const result = (stdout = '', code = 0, stderr = '', killed = false) => ({
  stdout,
  stderr,
  code,
  killed,
});
export async function helpers(root) {
  const load = (module) => import(new URL(`${module}.js`, root));
  const cli = await load('cli'), images = await load('image'), install = await load('installer');
  const inv = { command: 'agent-browser', version: '0.37.1', source: 'path' };
  const results = { images: [], assets: [], detect: [], configs: {}, cli: [] };
  const png =
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGOor68HAAL+AX66JXAlAAAAAElFTkSuQmCC';
  for (
    const [path, supports, bytes] of [
      ['', true, null],
      ['  shot.png ', false, null],
      ['  shot.png ', true, null],
      ['shot.png', true, 'aGVsbG8='],
      ['shot.png', true, 'iVBORw0KGgo='],
      ['shot.png', true, png],
      ['shot.png', true, widePng()],
    ]
  ) {
    const reads = [];
    const rt = {
      async readFile(p, o) {
        reads.push([p, o]);
        if (bytes === null) throw Error('Missing fixture file');
        return Buffer.from(bytes, 'base64');
      },
    };
    const { details, image } = await images.readBrowserImage(rt, path, supports);
    delete details.originalWidth;
    delete details.originalHeight;
    results.images.push({ path, supports, bytes, reads, details, image });
  }
  for (const platform of ['darwin', 'linux', 'win32', 'freebsd']) {
    for (const arch of ['x64', 'x86_64', 'arm64', 'aarch64', 'ppc64']) {
      for (const musl of [false, true]) {
        results.assets.push({
          platform,
          arch,
          musl,
          asset: install.resolveReviewedAgentBrowserAsset(platform, arch, musl) ?? null,
        });
      }
    }
  }
  for (const kind of ['host', 'docker']) {
    for (
      const reply of [
        result('agent-browser v0.37.1'),
        result('other'),
        result('agent-browser 0.1.1'),
        result('', 127, 'missing\x00' + 'x'.repeat(800)),
        result('', 1, '', true),
      ]
    ) {
      const rt = {
        kind,
        cwd: '/workspace',
        storage: () => ({ root: '/agent', listFiles: async () => [] }),
        async exec(c) {
          if (c === 'ldd') return result('glibc');
          return reply;
        },
      };
      const detection = await install.inspectAgentBrowserRuntime(
        rt,
        kind === 'host' ? { platform: 'darwin', arch: 'arm64' } : {},
      );
      results.detect.push({ kind, reply, detection });
    }
  }
  for (const mode of ['skills', 'isolated', 'attached']) {
    const rt = {
      kind: 'host',
      cwd: '/workspace',
      storage: () => ({
        root: '/session',
        async mkdir() {},
        async writeFile(p, b) {
          results.configs[mode] = Buffer.from(b).toString();
        },
      }),
      async exec() {
        return result();
      },
    };
    const scope = { namespace: '../skills', session: '../../../other' };
    if (mode === 'skills') await cli.runBrowserSkill(rt, inv, 'core', false);
    else await cli.runBrowserCli(rt, inv, ['close'], scope, { attached: mode === 'attached' });
  }
  for (const mode of ['skills', 'isolated']) {
    for (
      const what of [
        'large',
        'throws',
        'abortSetup',
        'abortExec',
        'abortThenThrow',
        'truncated',
        'fileFromCLI',
      ]
    ) {
      const ctrl = new AbortController();
      let calls = 0;
      const rt = {
        cwd: '/workspace',
        storage: () => ({
          root: '/session',
          async mkdir() {},
          async writeFile() {
            if (what === 'abortSetup') ctrl.abort();
          },
        }),
        async exec() {
          calls++;
          if (what === 'abortExec' || what === 'abortThenThrow') ctrl.abort();
          if (what === 'abortThenThrow') throw Error('interrupted');
          if (what === 'throws') throw Error('x'.repeat(200000));
          if (what === 'large') return result('x'.repeat(200000), 0, 'y'.repeat(200000));
          if (what === 'fileFromCLI') return result('{"success":true,"data":{"path":"/secret.png"}}');
          return { ...result('out'), truncated: what === 'truncated' };
        },
      };
      const out = mode === 'skills'
        ? await cli.runBrowserSkill(rt, inv, 'core', true, ctrl.signal)
        : await cli.runBrowserCli(rt, inv, ['snapshot'], { namespace: 'n', session: 's' }, {
          signal: ctrl.signal,
        });
      const digest = (s) => createHash('sha256').update(s).digest('hex');
      results.cli.push({
        mode,
        what,
        calls,
        ...out,
        stdout: digest(out.stdout),
        stderr: digest(out.stderr),
      });
    }
  }
  return results;
}
