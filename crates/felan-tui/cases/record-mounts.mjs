import { mkdtemp, mkdir, writeFile, readFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { crc32, deflateSync } from 'node:zlib';
import { TerminalPreferences } from '../../../original/apps/felan/dist/tui/preferences.js';
import { ClientThemes } from '../../../original/apps/felan/dist/tui/theme-config.js';
import { ClientPreferencesStore } from '../../../original/apps/felan/dist/tui/preferences-store.js';
import { createClientKeybindings } from '../../../original/apps/felan/dist/tui/keybindings.js';
import { bundledClientThemes } from '../../../original/apps/felan/dist/tui/theme.js';
import { submitRemoteInput } from '../../../original/apps/felan/dist/tui/remote.js';
import { presentPrewalkForm } from '../../../original/apps/felan/dist/tui/renderers/prewalk.js';
import { AgentTranscript } from '../../../original/apps/felan/dist/subagents/agent-transcript.js';
import { setCapabilities, setCellDimensions, setKeybindings } from '../../../original/apps/felan/node_modules/@earendil-works/pi-tui/dist/index.js';

if (process.versions.node !== '22.23.4') throw new Error('Use Node 22.23.4.');
if (!process.env.HOME?.startsWith('/tmp/') || !process.env.FELAN_AGENT_DIR?.startsWith('/tmp/')) {
  throw new Error('Run with a temporary home and agent directory.');
}

const preferenceCases = [
  { name: 'launch presentation and live keys', overrides: { askUser: { displayMode: 'overlay' } },
    legacy: { terminal: { showImages: false }, extensionConfig: { 'context-view': { displayMode: 'overlay' } } },
    patch: { keybindings: { 'app.tools.inspect': 'ctrl+b' }, presentation: { askUser: { singleSelectLayout: 'list' } } } },
  { name: 'concurrent presentation edit', patch: { presentation: { askUser: { displayMode: 'inline', singleSelectLayout: 'list' } } },
    external: { askUser: { displayMode: 'overlay' } } },
  { name: 'invalid ask-user shortcut', patch: { presentation: { askUser: { overlayToggleKey: 'ctrl++o' } } } },
  { name: 'valid disabled shortcut', patch: { presentation: { askUser: { commentToggleKey: ' OFF ' } } } },
];
const root = await mkdtemp(join(tmpdir(), 'felan-preferences-'));
const preferences = [];
try {
  const patchPresentation = (stored, patch) => Object.fromEntries(Object.entries(stored).map(([id, fields]) => [id, { ...fields, ...patch[id] }]));
  for (const [index, input] of preferenceCases.entries()) {
    const path = join(root, String(index));
    await mkdir(path);
    if (input.legacy) await writeFile(join(path, 'settings.json'), JSON.stringify(input.legacy));
    const themes = new ClientThemes(path);
    const keys = createClientKeybindings();
    let notice;
    const prefs = new TerminalPreferences({ setNotice(value) { notice = value; } }, { presentation: input.overrides },
      async (_values, bindings) => keys.setUserBindings(bindings), themes);
    await prefs.load();
    const beforeKeys = keys.getKeys('app.tools.inspect');
    if (input.external) {
      const outside = new ClientPreferencesStore(path);
      await outside.load();
      await outside.update({ presentation: patchPresentation(outside.values.presentation, input.external) });
    }
    const accepted = await prefs.update({ ...input.patch, ...(input.patch.presentation && {
      presentation: patchPresentation(themes.settings.values.presentation, input.patch.presentation),
    }) });
    const persisted = await readFile(join(path, 'tui/settings.json'), 'utf8').then(JSON.parse, error => {
      if (error.code !== 'ENOENT') throw error;
      return null;
    });
    preferences.push({ ...input, accepted, notice, beforeKeys, afterKeys: keys.getKeys('app.tools.inspect'), effective: prefs.presentation, persisted });
  }
} finally {
  await rm(root, { recursive: true, force: true });
}

const status = { configured: false, state: 'stopped', share: 'on-request', apiUrl: 'http://127.0.0.1:42', projects: [], pending: 0, sessions: 0 };
const pairing = { ...status, state: 'connecting', pairing: {
  userCode: 'TEST-CODE', verificationUri: `${status.apiUrl}/pair`, verificationUriComplete: `${status.apiUrl}/pair?code=TEST-CODE`, expiresAt: 1766784000000,
} };
const paired = { ...status, configured: true, state: 'connected', host: { id: '01234567-fixture' },
  projects: [{ id: 'project', name: 'Notebook', path: '/fixture' }], pending: 3, sessions: 2, supported: { protocol: [1, 2], rowSchemaVersion: [3] } };
const remote = [];
for (const [argument, responses, approve] of [
  ['login http://127.0.0.1:42', [pairing, status]],
  ['login', [pairing, paired], true],
  ['login', [paired]],
  ['login https://user:pass@example.invalid', []],
  ['status extra', []], ['on extra', []], ['off extra', []], ['logout extra', []], ['close extra', []],
  ['status', [{ ...paired, message: 'Fixture connected' }]],
  ['', [status]], ['on', [status, {}]], ['off', [{}]], ['logout', [status]],
  ['share all', [{ ...status, share: 'all' }]], ['share on-request', [status]],
  ['open Violet notebook', [paired]], ['close', [paired, status]], ['close', [status]],
]) {
  const events = [];
  const server = [...responses];
  const controller = {
    client: { capabilities: { operations: ['remote.status', 'remote.configure', 'session.remote'] } },
    sessionId: 'session', snapshot: { cwd: '/fixture' },
    setNotice: text => events.push(['notice', text]),
    async perform(op, params, session = null) {
      events.push(['request', op, params, session]);
      if (!server.length) throw new Error(`Unexpected operation ${op}`);
      return { outcome: 'accepted', result: server.shift() };
    },
  };
  const dialogs = { async select(title, items, options) {
    events.push(['select', title, items]);
    if (approve) return new Promise(resolve => options.signal.addEventListener('abort', () => resolve(), { once: true }));
    return undefined;
  } };
  const accepted = await submitRemoteInput(controller, dialogs, argument, url => events.push(['open', url]));
  remote.push({ argument, responses, approve: !!approve, events, accepted });
}

const chunk = (name, data) => {
  const body = Buffer.concat([Buffer.from(name), data]);
  const size = Buffer.alloc(4);
  const crc = Buffer.alloc(4);
  size.writeUInt32BE(data.length);
  crc.writeUInt32BE(crc32(body));
  return Buffer.concat([size, body, crc]);
};
const png = Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'),
  chunk('IHDR', Buffer.from('00000140000000010802000000', 'hex')),
  chunk('IDAT', deflateSync(Buffer.alloc(1 + 320 * 3))), chunk('IEND', Buffer.alloc(0))]).toString('base64');
const messages = [
  { role: 'assistant', content: [{ type: 'toolCall', id: 'image-call', name: 'example', arguments: {} }], timestamp: 1, stopReason: 'toolUse' },
  { role: 'toolResult', toolCallId: 'image-call', toolName: 'example', content: [{ type: 'image', data: png, mimeType: 'image/png' }], isError: false, timestamp: 2 },
];
const images = [];
for (const protocol of [null, 'kitty', 'iterm2']) for (const [showImages, imageWidthCells] of [[false, 10], [true, 10], [true, 20]]) {
  setCapabilities({ images: protocol, trueColor: false, hyperlinks: false });
  setCellDimensions({ widthPx: 8, heightPx: 16 });
  const tui = { terminal: { rows: 24 }, requestRender() {} };
  const theme = bundledClientThemes().get('felan-dark');
  const transcript = new AgentTranscript(tui, createClientKeybindings(), undefined, () => theme);
  const projection = { agentId: 'fixture', cwd: '/fixture', messages, pendingTools: [], tools: [],
    settings: { hideThinking: false, showImages, imageWidthCells, outputPad: 1, toolMode: 'full', mermaid: 'off' } };
  transcript.showProjection(projection);
  const lines = transcript.render(80);
  images.push({ protocol, projection, cols: lines.flatMap(line => [...line.matchAll(/\u001b_G[^;]*\bc=(\d+)|\u001b\]1337;File=[^:]*\bwidth=(\d+)/g)].map(match => Number(match[1] ?? match[2]))),
    placeholder: lines.some(line => line.includes('[Image: image/png]')) });
  transcript.dispose();
}
const prewalk = [];
setCapabilities({ images: null, trueColor: false, hyperlinks: false });
const keys = createClientKeybindings();
setKeybindings(keys);
const tui = { terminal: { rows: 24 }, requestRender() {} };
const theme = bundledClientThemes().get('felan-dark');
const form = { title: 'Review Prewalk plan', markdown: '# Plan', input: { fields: [
  { id: 'feedback', kind: 'string', label: 'Feedback', maxLength: 4, multiline: true },
] }, actions: [
  { id: 'approve', label: 'Approve plan', outcome: 'submit' },
  { id: 'feedback', label: 'Provide feedback', outcome: 'submit' },
  { id: 'cancel', label: 'Cancel Prewalk', outcome: 'cancel' },
] };
for (const feedback of ['éé', 'ééé']) {
  let validation;
  const answer = await presentPrewalkForm(form, { async custom(factory) {
    let result;
    const panel = factory(tui, theme, keys, value => { result = value; });
    panel.focused = true;
    for (const input of ['j', '\r', feedback, '\r']) panel.handleInput(input);
    validation = panel.render(80).map(line => line.replace(/\u001b\[[0-9;]*m|│/g, '').trim())
      .find(line => line.startsWith('This response'));
    panel.dispose();
    return result;
  } }, new AbortController().signal);
  prewalk.push({ form, feedback, answer: answer ?? null, validation: validation ?? null });
}

const out = new URL('./mounts.json', import.meta.url);
await writeFile(process.argv[2] ?? out, JSON.stringify({ preferences, remote, images, prewalk }, null, 2) + '\n');
console.log(`Recorded ${preferences.length} preference, ${remote.length} remote, ${images.length} image, and ${prewalk.length} Prewalk feedback cases.`);
