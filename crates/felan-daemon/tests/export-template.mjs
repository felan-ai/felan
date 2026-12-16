import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import assert from 'node:assert/strict';
import { runInNewContext } from 'node:vm';
import { offlineEnvironment } from '../../../migration/tools/offline-environment.mjs';

const crate = dirname(dirname(fileURLToPath(import.meta.url)));
const dist = resolve(crate, '../../original/apps/daemon/node_modules/@earendil-works/pi-coding-agent/dist');
const assets = join(crate, 'src/session_files/html');
const oracle = join(crate, 'tests/export-usage.json');
const mode = process.argv[2];
assert([undefined, '--record-usage', '--check-usage'].includes(mode));

const usage = (input, output, cacheRead, cacheWrite, cost) => ({ input, output, cacheRead, cacheWrite, cost });
const entries = [
  { type: 'message', message: { role: 'user', content: 'Fixture' } },
  { type: 'message', message: { role: 'assistant', provider: 'fixture', model: 'mixed',
    content: [{ type: 'toolCall' }], usage: usage(3, 5, 7, 11, { input: 0.02, output: 0.05, total: 0.02 }) } },
  { type: 'message', message: { role: 'toolResult', usage: usage(13, 17, 19, 23, { input: 0.01, cacheRead: 0.02 }) } },
  { type: 'usage', usage: usage(29, 31, 37, 41, { input: 0.15, total: 0 }) },
  { type: 'compaction', usage: usage(43, 47, 53, 59, { output: 0.01, total: 0.04 }) },
  { type: 'branch_summary', usage: usage(61, 67, 71, 73, { cacheWrite: 0.01 }) },
  { type: 'usage' },
];

function renderHeader(html, data) {
  const extract = name => {
    const source = html.match(new RegExp(`^      function ${name}\\([^]*?^      }$`, 'm'));
    assert(source, `Missing export function ${name}`);
    return source[0];
  };
  return runInNewContext(`
    ${['escapeHtml', 'formatTokens', 'computeStats', 'renderHeader'].map(extract).join('\n')}
    const globalStats = computeStats(entries);
    renderHeader();
  `, { ...data, hasSystemEntries: true, thinkingExpanded: false, toolOutputsExpanded: false, showHiddenMessages: false });
}

if (mode === '--check-usage') {
  const { data, header } = JSON.parse(readFileSync(oracle, 'utf8'));
  assert.equal(renderHeader(readFileSync(join(assets, 'template.html'), 'utf8'), data), header);
} else {
  const root = mkdtempSync('/tmp/felan-html-template-');
  try {
    Object.assign(process.env, offlineEnvironment(root), { HOME: root, TMPDIR: root, PI_OFFLINE: '1' });
    globalThis.fetch = () => { throw Error('HTML export cannot make network requests'); };
    process.env.PI_CODING_AGENT_DIR = process.env.FELAN_AGENT_DIR = join(root, 'agent');
    const { exportSessionToHtml } = await import(pathToFileURL(join(dist, 'core/export-html/index.js')));
    const file = join(root, 'template.html');
    writeFileSync(file, '');
    const manager = { getSessionFile: () => file, getEntries: () => [], getHeader: () => ({}), getLeafId: () => null };
    if (mode === '--record-usage') {
      await exportSessionToHtml({ ...manager, getEntries: () => entries }, {}, { outputPath: file, themeName: 'system' });
      const html = readFileSync(file, 'utf8');
      const payload = html.match(/id="session-data"[^>]*>([^<]+)<\/script>/);
      assert(payload, 'Missing session data');
      const data = JSON.parse(Buffer.from(payload[1], 'base64').toString('utf8'));
      writeFileSync(oracle, JSON.stringify({ data, header: renderHeader(html, data) }, null, 2) + '\n');
    } else {
      await generateAssets(manager, file, exportSessionToHtml);
    }
  } finally { rmSync(root, { recursive: true, force: true }); }
}

async function generateAssets(manager, file, exportSessionToHtml) {
  mkdirSync(assets, { recursive: true });
  let layout;
  for (const name of ['system', 'dark', 'light']) {
    await exportSessionToHtml(manager, {}, { outputPath: file, themeName: name });
    const html = readFileSync(file, 'utf8');
    assert.ok(html.includes('?!$&|:<=>@^~]'), 'Expected literal Highlight.js replacement');
    assert.ok(html.includes('$${totalCost.toFixed(3)}'), 'Expected currency marker in cost expression');
    const css = html.match(/<style>([\s\S]*?)<\/style>/)[1];
    const data = Buffer.from(JSON.stringify({header:{},entries:[],leafId:null})).toString('base64');
    assert.ok(html.includes(`type="application/json">${data}</script>`));
    const template = html.replace(css, '{{CSS}}').replace(data, '{{SESSION_DATA}}');
    assert.equal(layout ?? template, template);
    layout = template;
    writeFileSync(join(assets, `${name}.css`), css);
  }
  writeFileSync(join(assets, 'template.html'), layout);
}
