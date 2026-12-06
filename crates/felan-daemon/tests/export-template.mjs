import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import assert from 'node:assert/strict';

const crate = dirname(dirname(fileURLToPath(import.meta.url)));
const dist = resolve(crate, '../../apps/daemon/node_modules/@earendil-works/pi-coding-agent/dist');
const assets = join(crate, 'src/session_files/html');
const root = mkdtempSync('/tmp/felan-html-template-');
try {
  process.env.HOME = root;
  process.env.PI_CODING_AGENT_DIR = process.env.FELAN_AGENT_DIR = join(root, 'agent');
  const { exportSessionToHtml } = await import(pathToFileURL(join(dist, 'core/export-html/index.js')));
  const file = join(root, 'template.html');
  writeFileSync(file, '');
  const manager = { getSessionFile: () => file, getEntries: () => [], getHeader: () => ({}), getLeafId: () => null };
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
} finally { rmSync(root, { recursive: true, force: true }); }
