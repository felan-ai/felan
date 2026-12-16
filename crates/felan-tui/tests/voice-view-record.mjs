import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';

if (process.versions.node !== '22.23.4') throw new Error('Use Node.js 22.23.4.');
const root = fileURLToPath(new URL('../../../', import.meta.url));
const isolated = await mkdtemp(resolve(tmpdir(), 'felan-voice-view-'));
const previous = { ...process.env };
const nativePlatform = process.platform;
try {
  process.env.HOME = isolated;
  process.env.FELAN_AGENT_DIR = resolve(isolated, 'agent');
  process.env.FELAN_DEPENDENCY_INSTALLS = 'deny';
  process.env.TERM = 'xterm-256color';
  process.env.COLORTERM = 'truecolor';
  delete process.env.NO_COLOR;
  await mkdir(process.env.FELAN_AGENT_DIR);
  const { renderVoice } = await import(new URL('../../../original/apps/felan/dist/voice/terminal/view.js', import.meta.url));
  const { bundledClientThemes } = await import(new URL('../../../original/apps/felan/dist/tui/theme.js', import.meta.url));
  const themes = bundledClientThemes();
  const ready = {
    phase: 'off', mode: 'idle', micMuted: true,
    settings: { provider: 'openai-codex', model: 'gpt-live-1.1-codex', key: 'f8', updates: 'immediate' },
    sessions: [], captions: [],
  };
  const records = [];
  const add = (name, status, width, rows, kitty = true, platform) => {
    Object.defineProperty(process, 'platform', { value: platform ?? nativePlatform });
    for (const theme of ['felan-dark', 'felan-light']) {
      records.push({ name, theme, platform, status, width, rows, kitty,
        expected: renderVoice(status, width, rows, kitty, themes.get(theme)) });
    }
  };
  for (const phase of ['off', 'connecting', 'listening', 'speaking']) {
    for (const mode of ['idle', 'push-to-talk', 'call']) {
      for (const key of ['f8', 'right-option', 'ctrl+f8', 'f9']) {
        for (const kitty of [false, true]) {
          for (const [width, rows] of [[90, 12], [80, 22], [44, 11], [27, 1], [6, 1], [1, 1]]) {
            add('phase-key-controls', { ...ready, phase, mode, settings: { ...ready.settings, key } }, width, rows, kitty);
          }
        }
      }
    }
  }
  const sessions = [
    { session: 'idle1', title: 'Idle A', state: 'idle' },
    { session: 'work1', title: 'Work A', state: 'working' },
    { session: 'idle2', title: 'Idle B', state: 'idle' },
    { session: 'wait1', title: '等待', state: 'waiting', detail: 'A slow query or a long question' },
    { session: 'wait2', title: 'Waiting on a long response', state: 'waiting' },
    { session: 'work2', title: 'Work B', state: 'working' },
    { session: 'idle3', title: 'Idle C', state: 'idle' },
    { session: 'idle4', title: 'A hidden title must not be used for layout', state: 'idle' },
  ];
  for (const count of [0, 1, 2, 5, 6, 7, 8]) {
    for (const rows of [2, 3, 4, 5, 8, 11, 12, 17, 18, 22, 30, 40]) {
      for (const width of [1, 13, 60, 90]) {
        add('session-slots', { ...ready, sessions: sessions.slice(0, count), focus: 'work2' }, width, rows);
      }
    }
  }
  const captions = [
    { id: '1', speaker: 'user', text: 'An old caption that has already scrolled away', final: true },
    { id: '2', speaker: 'action', text: 'Action one.', final: true },
    { id: '3', speaker: 'action', text: 'Action two.', final: true },
    { id: '4', speaker: 'felan', text: 'Now check Safari too.', final: false },
    { id: '5', speaker: 'user', text: '🐈 🐈 界 é 👨‍👩‍👧‍👦 wordwithoutanyspaces and\n several\twords.', final: false },
  ];
  for (const count of [1, 2, 3, 4, 5]) {
    for (const width of [1, 2, 3, 5, 6, 13, 17, 27, 80]) {
      for (const rows of [2, 3, 4, 8, 9, 11, 12, 17, 18, 22]) {
        add('caption-wrap', { ...ready, captions: captions.slice(0, count) }, width, rows, false);
      }
    }
  }
  const untrusted = {
    ...ready, error: 'Audio\tfailed\x07', notice: '\x1b]8;;https://example.test\x07Updates\nwaiting\x1b]8;;\x07',
    sessions: [{ session: 'billing', title: ' Billing\x1b[2J\n cycle ', state: 'waiting', detail: 'Keep the\x1b_Gf=100;payload\x1b\\ cache?' }],
    captions: [{ id: '1', speaker: 'user', text: '\x1b[31mCheck\n the\tcache\x1b[0m', final: false }],
  };
  for (const width of [0, 1, 2, 3, 5, 6, 27, 60, 80]) {
    for (const rows of [0, 1, 2, 3, 4, 8, 11, 12, 17, 18, 22]) {
      add('sanitize-notices', untrusted, width, rows, false);
    }
  }
  for (const [error, notice] of [[undefined, undefined], ['', ''], [' \n\t', '\x07'], ['Error', undefined], [undefined, 'Notice'], ['Error', 'Notice']]) {
    for (const rows of [2, 3, 4, 8, 12, 18]) add('notice-space', { ...ready, error, notice }, 40, rows);
  }
  for (const provider of ['openai-codex', 'openai', 'unlisted\nprovider\x07']) {
    for (const model of ['gpt-live', 'gpt-live-custom', 'gpt-lively', 'a\n model\x1b[31m']) {
      for (const rows of [5, 17, 18]) add('subtitle', { ...ready, settings: { ...ready.settings, provider, model } }, 80, rows);
    }
  }
  for (const platform of ['darwin', 'linux']) {
    for (const settings of [undefined, { ...ready.settings, key: ' \n\t' }]) {
      for (const rows of [1, 12, 18]) {
        for (const kitty of [false, true]) add('default-key', { ...ready, settings }, 90, rows, kitty, platform);
      }
    }
  }
  add('reference', { ...ready, phase: 'listening', mode: 'call', focus: 'auth', notice: 'Updates waiting.', sessions: [
    { session: 'auth', title: 'auth-flow', state: 'working', detail: 'Checking Safari' },
    { session: 'billing', title: 'billing', state: 'waiting', detail: 'Keep the cache?' },
    { session: 'memory', title: 'memory', state: 'idle' },
  ], captions: [
    { id: '1', speaker: 'user', text: 'Have auth check Safari too.', final: true },
    { id: '2', speaker: 'action', text: 'Steered auth-flow.', final: true },
    { id: '3', speaker: 'felan', text: 'On it. I asked auth-flow to check Safari too.', final: true },
  ] }, 80, 22);
  const output = resolve(root, 'crates/felan-tui/tests/voice-view-cases.json');
  await writeFile(output, JSON.stringify(records) + '\n');
  console.log(`Recorded ${records.length} original render cases in ${output}`);
} finally {
  Object.defineProperty(process, 'platform', { value: nativePlatform });
  for (const key of Object.keys(process.env)) if (!(key in previous)) delete process.env[key];
  Object.assign(process.env, previous);
  await rm(isolated, { recursive: true, force: true });
}
