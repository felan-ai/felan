import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { globSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = new URL('../../../../', import.meta.url);
const originalRoot = new URL('original/', root);
const wait = text => ({ wait: { text, timeoutMs: 12000 } });
const settle = { wait: { settle: true, timeoutMs: 12000 } };
const legacy = { transcript: 'insights-blue' };
const resumeTree = [
  { prompt: '/resume' }, wait('What color was the second bicycle?'),
  { text: 'second bicycle' }, settle,
  { keys: 'Enter' }, wait('It was blue.'), settle,
  { prompt: '/tree' }, wait('Session tree'),
];

const copyFixture = process.env.FELAN_TUI_V12A_COPY_FIXTURE === '1';
if (copyFixture) {
  // Pi tries its native pasteboard before pbcopy. The runner must stage a dependency tree without that binary.
  assert.equal(globSync('node_modules/.pnpm/@earendil-works+pi-tui@*/node_modules/@earendil-works/pi-tui/native/darwin/**/*.node', {
    cwd: fileURLToPath(originalRoot),
  }).length, 0, 'Refusing clipboard scenario with a native Pi pasteboard helper');
}

const treeCopy = {
  id: 'v12a-tree-copy',
  legacy,
  tools: {
    pbcopy: { script: '/bin/cat > "$TMPDIR/tree-clipboard.txt"' },
    'fixture-clipboard-read': { script: 'printf "Fixture clipboard: "; /bin/cat "$TMPDIR/tree-clipboard.txt"; printf "\n"' },
  },
  steps: [
    ...resumeTree, { keys: 'C-u' }, wait('[user]'),
    { keys: 'C-x' }, wait('Text preview copied.'), settle, { checkpoint: 'copy-status' },
    { keys: 'Escape' }, settle, { prompt: '!!fixture-clipboard-read' },
    wait('Fixture clipboard: What color was the second bicycle?'), settle, { checkpoint: 'copied-text' },
  ],
};

const label = {
  type: 'label', id: 'ab12bc37', parentId: 'ab12bc36', timestamp: '2022-01-03T03:04:09.000Z',
  targetId: 'ab12bc35', label: 'blue notebook',
};
const treeLabelTime = {
  id: 'v12a-tree-label-time',
  legacy,
  tools: {
    'fixture-tree-label': { script: `set -- "$FELAN_AGENT_DIR"/sessions/*/*_insights-blue.jsonl
[ "$#" -eq 1 ] && [ -f "$1" ] || exit 1
printf '%s\n' '${JSON.stringify(label)}' >> "$1" || exit 1
printf 'Fixture label set.\n'` },
  },
  steps: [
    // Sourcing avoids macOS scanning a fresh executable before this shell-only fixture can print its result.
    { prompt: '!!. fixture-tree-label' }, wait('Fixture label set.'), settle,
    ...resumeTree, wait('blue notebook'),
    { keys: 'T' }, wait('22/1/3 03:04'), settle, { checkpoint: 'label-time' },
  ],
};

export const original = [...(copyFixture ? [treeCopy] : []), treeLabelTime];
export const k4 = [];
export const full = [];

const programs = ['pbcopy', 'clip', 'termux-clipboard-set', 'wl-copy', 'xclip', 'xsel', 'wslpath', 'powershell.exe'];

async function recordOneClipboardCase(platform, kernel) {
  // The copy of Pi that the original's client loads. A glob over the package store can find a second copy.
  const helper = pathToFileURL(realpathSync(new URL('apps/felan/node_modules/@earendil-works/pi-coding-agent/dist/utils/clipboard.js', originalRoot)));
  const module = source => ({ url: `data:text/javascript,${encodeURIComponent(source)}`, shortCircuit: true });
  registerHooks({ resolve(specifier, context, next) {
    if (context.parentURL?.endsWith('/utils/clipboard.js')) {
      if (specifier === 'node:os') return module(`export const platform = () => ${JSON.stringify(platform)}; export { tmpdir } from 'node:os';`);
      if (specifier === '@earendil-works/pi-tui') return module('export const getNativeClipboard = () => undefined;');
    }
    if (specifier === 'node:fs' && context.parentURL?.endsWith('/utils/wsl.js')) {
      return module(`export const readFileSync = () => ${JSON.stringify(kernel)};`);
    }
    return next(specifier, context);
  } });
  const { copyToClipboard } = await import(helper);
  try { await copyToClipboard(readFileSync(0, 'utf8')); }
  catch (error) { process.stderr.write(error.message); }
}

function recordClipboardCases() {
  const file = new URL('crates/felan-tui/src/clipboard.rs', root);
  const source = readFileSync(file, 'utf8');
  const script = /const TEST_COMMAND: &str = r#"([\s\S]*?)"#;/.exec(source)[1];
  const cases = [];
  const display = { DISPLAY: ':fixture' }, wayland = { WAYLAND_DISPLAY: 'fixture' };
  const termux = { TERMUX_VERSION: 'fixture' }, wsl = { WSL_INTEROP: 'fixture' };
  const check = (name, platform, env, ok = [], text = 'café 🐈\nnext line', repeat = 1, slow = [], kernel = 'Linux version fixture') => {
    const dir = mkdtempSync('/tmp/felan-clipboard-record-');
    try {
      for (const program of programs) writeFileSync(join(dir, program), script, { mode: 0o700 });
      for (const program of ok) writeFileSync(join(dir, `ok-${program}`), '');
      for (const program of slow) writeFileSync(join(dir, `slow-${program}`), '');
      const { stdout, stderr, status, error } = spawnSync(process.execPath, [fileURLToPath(import.meta.url), '--record-one', platform, kernel], {
        env: { PATH: dir, TMPDIR: dir, HOME: dir, ...env }, input: text.repeat(repeat), encoding: 'utf8', timeout: 18000,
      });
      assert.ifError(error);
      assert.equal(status, 0, stderr);
      assert(!readdirSync(dir).some(entry => entry.startsWith('pi-wsl-clip-')));
      const calls = readdirSync(dir).includes('calls') ? readFileSync(join(dir, 'calls'), 'utf8') : '';
      const osc52 = stdout.length <= 100 ? stdout : [stdout.length, stdout.slice(0, 16), stdout.slice(-16)];
      cases.push({ name, platform, env, ok, text, repeat, slow, kernel, expected: { error: stderr || null, calls, osc52 } });
    } finally { rmSync(dir, { recursive: true }); }
  };
  check('macOS', 'darwin', {}, ['pbcopy']);
  check('macOS failure', 'darwin', {});
  check('Windows', 'win32', {}, ['clip']);
  check('Android', 'android', { ...termux, ...wayland }, ['termux-clipboard-set']);
  check('Android failure', 'android', termux);
  check('Linux Wayland before X11', 'linux', { ...wayland, ...display }, ['wl-copy']);
  check('Linux X11', 'linux', display, ['xclip']);
  check('Linux tool order', 'linux', { ...termux, ...wayland, ...display }, ['xsel']);
  check('Linux Wayland failure', 'linux', { ...wayland, ...display });
  check('Linux X11 failure', 'linux', display);
  check('Command times out', 'linux', display, ['xclip', 'xsel'], 'timeout', 1, ['xclip']);
  check('Headless', 'linux', {});
  check('OSC 52 size limit', 'linux', {}, [], 'é', 37500);
  check('OSC 52 oversized', 'linux', {}, [], 'é', 37501);
  check('SSH direct then OSC 52', 'linux', { ...display, SSH_CONNECTION: 'fixture' }, ['xclip']);
  check('Mosh OSC 52 after failure', 'linux', { ...wayland, MOSH_CONNECTION: 'fixture' });
  check('OSC 52 explicit remote opt-in', 'darwin', { PI_CLIPBOARD_OSC52: '1' }, ['pbcopy']);
  check('WSL PowerShell', 'linux', wsl, ['wslpath', 'powershell.exe']);
  check('WSL Windows Terminal', 'linux', { ...wsl, WT_SESSION: 'fixture' }, ['wslpath']);
  check('WSL path failure', 'linux', { ...wsl, ...display });
  check('WSL kernel and wslpath timeout', 'linux', {}, ['wslpath'], 'timeout', 1, ['wslpath'], 'Linux version fixture-Microsoft');
  replaceRecording(file, source, cases);
}

function replaceRecording(file, source, cases) {
  const marker = /(const RECORDING: &str = r#"\n)[\s\S]*?("#;)/;
  assert(marker.test(source));
  writeFileSync(file, source.replace(marker, (_, start, end) => start + cases.map(c => JSON.stringify(c)).join('\n') + '\n' + end));
}

function recordDates() {
  const file = new URL('crates/felan-tui/src/commands.rs', root);
  const cases = [
    ['America/New_York', '2025-03-09T04:59:00Z'],
    ['America/New_York', '2025-03-09T06:59:00Z'],
    ['America/New_York', '2025-03-09T07:00:00Z'],
    ['America/New_York', '2025-11-02T05:30:00Z'],
    ['America/New_York', '2025-11-02T06:30:00Z'],
    ['Asia/Kathmandu', '2025-12-31T23:59:00Z'],
  ].map(([zone, utc]) => {
    process.env.TZ = zone;
    const date = new Date(utc);
    return [zone, +date, date.getFullYear(), date.getMonth() + 1, date.getDate(), date.getHours(), date.getMinutes()];
  });
  replaceRecording(file, readFileSync(file, 'utf8'), cases);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (process.argv[2] === '--record-one') await recordOneClipboardCase(process.argv[3], process.argv[4]);
  if (process.argv[2] === '--record') { recordClipboardCases(); recordDates(); }
}
