import { createHash } from 'node:crypto';
import { readFile, writeFile } from 'node:fs/promises';
import { gzipSync } from 'node:zlib';

const original = new URL('../../../../original/packages/ext-browser/dist/installer.js', import.meta.url);
const hash = (algorithm, bytes, encoding) => createHash(algorithm).update(bytes).digest(encoding);
function archive(files) {
  const blocks = [];
  for (const [name, content] of files) {
    const bytes = Buffer.from(content), header = Buffer.alloc(512);
    header.write(name);
    for (const [offset, size, number] of [[100, 8, 0o755], [108, 8, 0], [116, 8, 0], [124, 12, bytes.length], [136, 12, 0]]) {
      header.write(number.toString(8).padStart(size - 1, '0') + '\0', offset);
    }
    header.fill(32, 148, 156);
    header[156] = 48;
    header.write('ustar\0', 257);
    header.write('00', 263);
    const checksum = header.reduce((sum, byte) => sum + byte, 0);
    header.write(checksum.toString(8).padStart(6, '0') + '\0 ', 148);
    blocks.push(header, bytes, Buffer.alloc((512 - bytes.length % 512) % 512));
  }
  return gzipSync(Buffer.concat([...blocks, Buffer.alloc(1024)]));
}
const installed = await import(original);
const version = installed.MANAGED_AGENT_BROWSER_VERSION;
const binary = Buffer.from('fixture reviewed browser binary\n');
const mainArchive = archive([['package/package.json', JSON.stringify({ version })], ['package/skill-data/core/SKILL.md', '# core']]);
const platformArchive = archive([['package/bin/agent-browser', binary]]);
const mainDigest = hash('sha512', mainArchive, 'base64');
const platformDigest = hash('sha512', platformArchive, 'base64');
const binaryDigest = hash('sha256', binary, 'hex');
let source = await readFile(original, 'utf8');
const reviewedMain = /const ARCHIVE_SHA512_BASE64 = '([^']+)'/.exec(source)[1];
const assets = [];
for (const platform of ['darwin', 'linux', 'win32', 'freebsd']) {
  for (const arch of ['x64', 'x86_64', 'arm64', 'aarch64', 'ppc64']) {
    for (const musl of [false, true]) {
      const asset = installed.resolveReviewedAgentBrowserAsset(platform, arch, musl) ?? null;
      assets.push({ platform, arch, musl, asset });
      if (asset) source = source.replaceAll(`'${asset.archiveSha512}'`, `'${platformDigest}'`).replaceAll(`'${asset.sha256}'`, `'${binaryDigest}'`);
    }
  }
}
source = source.replace("from './runtime-path.js'", `from '${new URL('runtime-path.js', original).href}'`)
  .replace('import { createHash, randomUUID }', 'import { createHash as nativeCreateHash, randomUUID }');
source += `\nfunction createHash(algorithm) { return { update(bytes) { if (algorithm === 'sha512' && nativeCreateHash(algorithm).update(bytes).digest('base64') === '${mainDigest}') return { digest() { return '${reviewedMain}'; } }; return nativeCreateHash(algorithm).update(bytes); } }; }\n`;
const installer = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);
const result = (stdout = '', code = 0, stderr = '') => ({ stdout, code, stderr, killed: false });
class Store {
  files = new Map();
  constructor(root) { this.root = root; }
  async readFile(path) { if (!this.files.has(path)) throw Error('Missing fixture file'); return this.files.get(path); }
  async writeFile(path, bytes) { this.files.set(path, Buffer.from(bytes)); }
  async mkdir() {}
  async listFiles(path) { return [...this.files.keys()].filter(key => key.startsWith(path + '/')).map(key => key.slice(path.length + 1)); }
  async remove(path, options) { for (const key of this.files.keys()) if (key === path || options?.recursive && key.startsWith(path + '/')) this.files.delete(key); }
}
const names = ['success', 'main-download', 'platform-download', 'main-digest', 'platform-digest', 'main-size', 'platform-size', 'main-extract', 'platform-extract', 'missing-package', 'wrong-package', 'missing-skill', 'empty-skill', 'missing-binary', 'binary-digest', 'chmod', 'probe-failure', 'wrong-version', 'no-version', 'marker-missing-platform', 'marker-wrong-platform', 'binary-tampered', 'binary-old-location', 'skill-removed', 'metadata-tampered'];
const cases = [];
for (const name of names) {
  const agent = new Store('/agent'), session = new Store('/session'), calls = [], statuses = [];
  agent.files.set('browser/agent-browser-0.37.1/installs/previous/bin/agent-browser-darwin-arm64', Buffer.from([7, 8, 9]));
  let main = 0, extracted = 0, probeMarker;
  const runtime = {
    kind: 'host', cwd: '/workspace', storage: scope => scope === 'agent' ? agent : session,
    async exec(command, args, options) {
      calls.push({ command, args, cwd: options.cwd, timeout: options.timeout });
      if (command === 'curl') {
        const platform = ++main === 2, label = platform ? 'platform' : 'main';
        if (name === label + '-download') return result('', 1, label + ' download failed');
        let bytes = platform ? platformArchive : mainArchive;
        if (name === label + '-digest') bytes = Buffer.from('changed archive');
        if (name === label + '-size') bytes = Buffer.alloc(96 * 1024 * 1024 + 1);
        session.files.set(args.at(-1).slice('/session/'.length), bytes);
      } else if (command === 'tar') {
        const platform = ++extracted === 2, label = platform ? 'platform' : 'main', dir = args[3].slice('/agent/'.length);
        if (name === label + '-extract') { agent.files.set(dir + '/partial', Buffer.from('partial')); return result('', 1, label + ' extract failed'); }
        if (platform) {
          if (name !== 'missing-binary') agent.files.set(dir + '/agent-browser', name === 'binary-digest' ? Buffer.from('changed binary') : binary);
        } else {
          if (name !== 'missing-package') agent.files.set(dir + '/package.json', Buffer.from(JSON.stringify({ version: name === 'wrong-package' ? '0.37.1' : version })));
          if (name !== 'missing-skill') agent.files.set(dir + '/skill-data/core/SKILL.md', Buffer.from(name === 'empty-skill' ? '' : '# core'));
        }
      } else if (command === 'chmod') {
        if (name === 'chmod') return result('', 1, 'chmod failed');
      } else {
        probeMarker = [...agent.files.keys()].some(path => path.endsWith('/.felan-install.json'));
        if (name === 'probe-failure') return result('', 1, 'probe failed');
        return result(name === 'no-version' ? 'other' : `agent-browser ${name === 'wrong-version' ? '0.37.1' : version}`);
      }
      return result();
    },
  };
  const environment = { platform: 'darwin', arch: 'arm64', musl: false };
  const detection = await installer.installManagedAgentBrowser(runtime, message => statuses.push(message), environment);
  if (detection.available) {
    const dir = detection.invocation.command.slice('/agent/'.length).replace(/\/bin\/agent-browser$/, '');
    const markerPath = dir + '/.felan-install.json';
    if (name.startsWith('marker-')) {
      const marker = JSON.parse(agent.files.get(markerPath));
      if (name === 'marker-missing-platform') delete marker.platformArchiveSha512;
      else marker.platformArchiveSha512 = 'changed';
      agent.files.set(markerPath, Buffer.from(JSON.stringify(marker)));
    }
    if (name === 'binary-tampered') agent.files.set(dir + '/bin/agent-browser', Buffer.from('changed binary'));
    if (name === 'binary-old-location') { agent.files.set(dir + '/bin/agent-browser-darwin-arm64', binary); agent.files.delete(dir + '/bin/agent-browser'); }
    if (name === 'skill-removed') agent.files.delete(dir + '/skill-data/core/SKILL.md');
    if (name === 'metadata-tampered') agent.files.set(dir + '/package.json', Buffer.from('{"version":"0.37.1"}'));
  }
  const managed = await installer.managedAgentBrowserExecutable(runtime, environment) ?? null;
  const snapshot = { detection, statuses, calls, probeMarker: probeMarker ?? null, managed, sessionFiles: [...session.files.keys()].sort(), agentFiles: [...agent.files].sort(([a], [b]) => a.localeCompare(b)).map(([path, bytes]) => [path, bytes.toString('base64')]) };
  const ids = new Map();
  const normalized = JSON.parse(JSON.stringify(snapshot).replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, id => { if (!ids.has(id)) ids.set(id, `<id${ids.size + 1}>`); return ids.get(id); }));
  cases.push({ name, expected: normalized });
}
const fixtureAsset = installer.resolveReviewedAgentBrowserAsset('darwin', 'arm64');
const output = JSON.stringify({ version, mainDigest, fixtureAsset, binary: binary.toString('base64'), mainArchive: mainArchive.toString('base64'), platformArchive: platformArchive.toString('base64'), assets, cases }, null, 2) + '\n';
const file = new URL('cases.json', import.meta.url);
if (process.argv.includes('--write')) await writeFile(file, output);
else if (await readFile(file, 'utf8') !== output) throw Error('Stale installer recording');
console.log(`${cases.length} installer cases and ${assets.length} asset mappings recorded from the original`);
