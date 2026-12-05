import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

const root = resolve(import.meta.dirname, '..');
const usingPnpm = process.env.npm_config_user_agent?.startsWith('pnpm/')
  && process.env.npm_execpath;
const command = usingPnpm
  ? (process.env.npm_node_execpath ?? process.execPath)
  : process.platform === 'win32'
    ? (process.env.ComSpec ?? 'cmd.exe')
    : 'pnpm';
const commandArgs = usingPnpm
  ? [process.env.npm_execpath, 'licenses', 'list', '--prod', '--json']
  : process.platform === 'win32'
    ? ['/d', '/s', '/c', 'pnpm.cmd licenses list --prod --json']
    : ['licenses', 'list', '--prod', '--json'];
const result = spawnSync(
  command,
  commandArgs,
  {
    cwd: root,
    encoding: 'utf8',
  },
);
if (result.error) {
  process.stderr.write(`${result.error.message}\n`);
  process.exit(1);
}
if (result.status !== 0) {
  process.stderr.write(result.stderr || result.stdout || `Unable to collect production dependency licenses (exit ${result.status ?? 'unknown'})\n`);
  process.exit(result.status ?? 1);
}

const inventory = JSON.parse(result.stdout);
const allowedLicenses = new Set([
  '0BSD',
  'Apache-2.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'BlueOak-1.0.0',
  'ISC',
  'MIT',
  'Unlicense',
]);
const errors = [];
const packages = [];

for (const [license, entries] of Object.entries(inventory)) {
  if (!allowedLicenses.has(license)) errors.push(`Production dependency license requires review: ${license}`);
  for (const entry of entries) {
    for (const version of entry.versions ?? []) packages.push(`${entry.name}@${version}`);
    if (entry.name.startsWith('@felan-cloud/')) {
      errors.push(`Public production closure contains private package ${entry.name}`);
    }
    if (entry.name === '@anthropic-ai/claude-agent-sdk') {
      errors.push('Public production closure contains the managed-only Claude Agent SDK');
    }
  }
}

const apachePackages = new Set((inventory['Apache-2.0'] ?? []).flatMap((entry) => (
  (entry.versions ?? []).map((version) => `${entry.name}@${version}`)
)));
if (!apachePackages.has('@agentclientprotocol/sdk@1.4.0')) {
  errors.push('@agentclientprotocol/sdk@1.4.0 must be reported under Apache-2.0');
}

for (const required of [
  '@agentclientprotocol/sdk@1.4.0',
  '@lydell/node-pty@1.2.0-beta.14',
  '@modelcontextprotocol/client@2.2.0',
  '@modelcontextprotocol/core@2.2.0',
  '@napi-rs/keyring@1.3.0',
  'koffi@3.3.2',
  'open@11.0.0',
  'typebox@1.1.38',
]) {
  if (!packages.includes(required)) errors.push(`Production license inventory is missing ${required}`);
}
const piPackageNames = [
  '@earendil-works/pi-agent-core',
  '@earendil-works/pi-ai',
  '@earendil-works/pi-codemode',
  '@earendil-works/pi-coding-agent',
  '@earendil-works/pi-mcp',
  '@earendil-works/pi-schema',
  '@earendil-works/pi-telemetry',
  '@earendil-works/pi-tui',
];
const piVersions = new Set();
for (const packageName of piPackageNames) {
  const matches = packages.filter((entry) => entry.startsWith(`${packageName}@`));
  if (matches.length === 0) {
    errors.push(`Production license inventory is missing ${packageName}`);
    continue;
  }
  for (const entry of matches) piVersions.add(entry.slice(packageName.length + 1));
}
if (piVersions.size !== 1) {
  errors.push(`Production Pi packages are not aligned: ${[...piVersions].sort().join(', ') || 'none'}`);
}

const notice = readFileSync(resolve(root, 'NOTICE'), 'utf8');
for (const requiredNotice of [
  '@agentclientprotocol/sdk 1.4.0',
  'https://github.com/agentclientprotocol/typescript-sdk',
  'Apache License 2.0',
  'Copyright 2025 Zed Industries, Inc. and contributors',
  'Pi from https://github.com/earendil-works/pi',
  '@lydell/node-pty 1.2.0-beta.14',
  'TypeBox 1.1.38',
  'pi-mcp-adapter 2.21.0',
  'pi-mcp-adapter 2.26.0',
  'pi-ask-user 0.14.0',
  '@howaboua/pi-codex-conversion 3.0.15',
  '@howaboua/pi-codex-conversion 3.0.26',
  '@modelcontextprotocol/client 2.2.0',
  '@napi-rs/keyring 1.3.0',
  'open 11.0.0',
  'Koffi 3.3.2',
  'pi-rtk-optimizer 0.9.0',
  'pi-claude-bridge 0.9.3',
  '874fa7c2678456336f23b64e784e2057e608d83e',
  '@felan-ai/ext-antigravity',
  '@juanbenjumea/pi-agy',
  'Microsoft MarkItDown 0.1.7',
  'https://github.com/JuliusBrussee/caveman',
  'pi-cbm 1.2.1',
  'codebase-memory-mcp 0.11.0',
]) {
  if (!notice.includes(requiredNotice)) errors.push(`NOTICE is missing ${requiredNotice}`);
}
const agentCoreNotice = readFileSync(resolve(root, 'packages/agent-core/NOTICE'), 'utf8');
if (!agentCoreNotice.includes('@lydell/node-pty 1.2.0-beta.14')) {
  errors.push('packages/agent-core/NOTICE is missing @lydell/node-pty 1.2.0-beta.14');
}
const outputStyleNotice = readFileSync(resolve(root, 'packages/ext-output-style/NOTICE'), 'utf8');
for (const requiredNotice of [
  'https://github.com/JuliusBrussee/caveman',
  'Copyright (c) 2026 Julius Brussee',
]) {
  if (!outputStyleNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-output-style/NOTICE is missing ${requiredNotice}`);
  }
}
const subagentsNotice = readFileSync(resolve(root, 'packages/ext-subagents/NOTICE'), 'utf8');
if (!subagentsNotice.includes('TypeBox 1.1.38')) {
  errors.push('packages/ext-subagents/NOTICE is missing TypeBox 1.1.38');
}
const askUserNotice = readFileSync(resolve(root, 'packages/ext-ask-user/NOTICE'), 'utf8');
for (const requiredNotice of [
  'https://github.com/mslavov/pi-extensions',
  'https://github.com/edlsh/pi-ask-user',
  '7e72e509fe45a5a87c4c2e176cb711de994a8c1d',
  'pi-ask-user 0.14.0',
  '2de7e145227f7a527e995e323a50e7ee9bf88b0e',
  'Pi-TUI',
  'TypeBox 1.1.38',
]) {
  if (!askUserNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-ask-user/NOTICE is missing ${requiredNotice}`);
  }
}
const backgroundBashNotice = readFileSync(resolve(root, 'packages/ext-background-bash/NOTICE'), 'utf8');
if (!backgroundBashNotice.includes('TypeBox 1.1.38')) {
  errors.push('packages/ext-background-bash/NOTICE is missing TypeBox 1.1.38');
}
const browserNotice = readFileSync(resolve(root, 'packages/ext-browser/NOTICE'), 'utf8');
for (const requiredNotice of [
  'agent-browser 0.37.1',
  'Apache License 2.0',
  'NDojTSXrIq7zS090T0VwI1uzBryZWvewgxXvS0swj8/5GGnziBZLmyhEkfETO8n4n3DsJpZbZkq9F/MV2rIQKw==',
  'TypeBox 1.1.38',
]) {
  if (!browserNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-browser/NOTICE is missing ${requiredNotice}`);
  }
}
const codexNotice = readFileSync(resolve(root, 'packages/ext-codex/NOTICE'), 'utf8');
for (const requiredNotice of [
  '@howaboua/pi-codex-conversion 3.0.8',
  '62d1501ac0c6acb39c4b4d225a9e9056a7ba3b91',
  '@howaboua/pi-codex-conversion 3.0.15',
  'b4b99630cda3c066749af0fb3ac9b8184b2a4c7d',
  'TypeBox 1.1.38',
]) {
  if (!codexNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-codex/NOTICE is missing ${requiredNotice}`);
  }
}
const codebaseMemoryNotice = readFileSync(resolve(root, 'packages/ext-codebase-memory/NOTICE'), 'utf8');
for (const requiredNotice of [
  'pi-cbm 1.2.1',
  '921a749d5cea74bda8f647542627ef9518fec272',
  'codebase-memory-mcp 0.11.0',
  '8972ea69c6ad94b1ef1d4ffbf0a92d78d2db1798',
  'TypeBox 1.1.38',
]) {
  if (!codebaseMemoryNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-codebase-memory/NOTICE is missing ${requiredNotice}`);
  }
}
const rtkOptimizerNotice = readFileSync(resolve(root, 'packages/ext-rtk-optimizer/NOTICE'), 'utf8');
for (const requiredNotice of [
  'pi-rtk-optimizer 0.9.0',
  'd155d253cb2f1358e34e717d47a82ebccb08cb8e',
]) {
  if (!rtkOptimizerNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-rtk-optimizer/NOTICE is missing ${requiredNotice}`);
  }
}
const markitdownNotice = readFileSync(resolve(root, 'packages/ext-markitdown/NOTICE'), 'utf8');
for (const requiredNotice of [
  'packages/pi-markitdown',
  '7e72e509fe45a5a87c4c2e176cb711de994a8c1d',
  'Microsoft MarkItDown 0.1.7',
  'https://github.com/microsoft/markitdown',
]) {
  if (!markitdownNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-markitdown/NOTICE is missing ${requiredNotice}`);
  }
}
const contextViewNotice = readFileSync(resolve(root, 'packages/ext-context-view/NOTICE'), 'utf8');
for (const requiredNotice of [
  'packages/pi-context',
  '7e72e509fe45a5a87c4c2e176cb711de994a8c1d',
  'Pi-TUI',
]) {
  if (!contextViewNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-context-view/NOTICE is missing ${requiredNotice}`);
  }
}
const insightsNotice = readFileSync(resolve(root, 'packages/ext-insights/NOTICE'), 'utf8');
for (const requiredNotice of ['packages/pi-insights', '7e72e509fe45a5a87c4c2e176cb711de994a8c1d']) {
  if (!insightsNotice.includes(requiredNotice)) errors.push(`packages/ext-insights/NOTICE is missing ${requiredNotice}`);
}
const promptHistoryNotice = readFileSync(resolve(root, 'packages/ext-prompt-history/NOTICE'), 'utf8');
for (const requiredNotice of [
  'packages/pi-prompt-history',
  '7e72e509fe45a5a87c4c2e176cb711de994a8c1d',
  'Pi-TUI',
]) {
  if (!promptHistoryNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-prompt-history/NOTICE is missing ${requiredNotice}`);
  }
}
const tasksNotice = readFileSync(resolve(root, 'packages/ext-tasks/NOTICE'), 'utf8');
if (!tasksNotice.includes('TypeBox 1.1.38')) {
  errors.push('packages/ext-tasks/NOTICE is missing TypeBox 1.1.38');
}
const modelToolsNotice = readFileSync(resolve(root, 'packages/ext-model-tools/NOTICE'), 'utf8');
if (!modelToolsNotice.includes('TypeBox 1.1.38')) {
  errors.push('packages/ext-model-tools/NOTICE is missing TypeBox 1.1.38');
}
const sessionCompactionNotice = readFileSync(resolve(root, 'packages/ext-session-compaction/NOTICE'), 'utf8');
for (const requiredNotice of [
  'pi-smart-compact 9.6.2',
  '687f72c45d27f98ca36d7d1ca9b3941817b0e223',
  '@sting8k/pi-vcc 0.7.2',
  'b1b8b3ad748e2c77e8a1da26dc384e58a5bb771f',
  'TypeBox 1.1.38',
]) {
  if (!sessionCompactionNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-session-compaction/NOTICE is missing ${requiredNotice}`);
  }
}
const fusionNotice = readFileSync(resolve(root, 'packages/ext-fusion/NOTICE'), 'utf8');
for (const requiredNotice of [
  'disler/fusion-harness',
  '01a348202482cad0e7d3c34eada180f711aaddd7',
  'No harness source',
]) {
  if (!fusionNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-fusion/NOTICE is missing ${requiredNotice}`);
  }
}
const claudeCodeNotice = readFileSync(resolve(root, 'packages/ext-claude-code/NOTICE'), 'utf8');
for (const requiredNotice of [
  'pi-claude-bridge 0.9.3',
  'https://github.com/elidickinson/pi-claude-bridge',
  '874fa7c2678456336f23b64e784e2057e608d83e',
  'Copyright (c) 2026 Eli Dickinson',
  'Prateek Sunal',
  'MIT License',
  'not bundled',
]) {
  if (!claudeCodeNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-claude-code/NOTICE is missing ${requiredNotice}`);
  }
}
const antigravityNotice = readFileSync(resolve(root, 'packages/ext-antigravity/NOTICE'), 'utf8');
for (const requiredNotice of [
  '@juanbenjumea/pi-agy',
  'https://github.com/huaxel/pi-agy',
  'MIT License',
  'No source code from',
  'not affiliated with or endorsed by Google',
]) {
  if (!antigravityNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-antigravity/NOTICE is missing ${requiredNotice}`);
  }
}
const webAccessNotice = readFileSync(resolve(root, 'packages/ext-web-access/NOTICE'), 'utf8');
for (const requiredNotice of [
  'pi-web-access 0.18.0',
  'https://github.com/nicobailon/pi-web-access',
  'd2aab00dcf0547572276d9de4bc4a2a49d640e13',
  '@mozilla/readability 0.6.0',
  'linkedom 0.16.11',
  'Turndown 7.2.0',
  'TypeBox 1.1.38',
  'undici 8.11.2',
]) {
  if (!webAccessNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-web-access/NOTICE is missing ${requiredNotice}`);
  }
}
const mcpNotice = readFileSync(resolve(root, 'packages/ext-mcp/NOTICE'), 'utf8');
for (const requiredNotice of [
  'pi-mcp-adapter 2.21.0',
  'eaf379782fddf836828811d1b71ad85d27bc70dd',
  'pi-mcp-adapter 2.26.0',
  '5ee81b47b571b3c4ac2e68a03812c64e3f95cb98',
  '1bf36719cec478a163bb52e3390182963aab9f85',
  '@modelcontextprotocol/client 2.2.0',
  'TypeBox 1.1.38',
]) {
  if (!mcpNotice.includes(requiredNotice)) {
    errors.push(`packages/ext-mcp/NOTICE is missing ${requiredNotice}`);
  }
}
const felanApiNotice = readFileSync(resolve(root, 'packages/ext-felan-api/NOTICE'), 'utf8');
if (!felanApiNotice.includes('TypeBox 1.1.38')) {
  errors.push('packages/ext-felan-api/NOTICE is missing TypeBox 1.1.38');
}
const tuiNotice = readFileSync(resolve(root, 'apps/felan/NOTICE'), 'utf8');
for (const requiredNotice of [
  '@agentclientprotocol/sdk 1.4.0',
  'https://github.com/agentclientprotocol/typescript-sdk',
  'Apache License 2.0',
  'Copyright 2025 Zed Industries, Inc. and contributors',
  '@napi-rs/keyring 1.3.0',
  'open 11.0.0',
  '@felan-ai/ext-codebase-memory',
  'codebase-memory-mcp 0.11.0',
  '@felan-ai/ext-session-compaction',
  '@felan-ai/ext-model-tools',
  '@felan-ai/ext-fusion',
  '@felan-ai/ext-claude-code',
  '@felan-ai/ext-antigravity',
  '@juanbenjumea/pi-agy',
]) {
  if (!tuiNotice.includes(requiredNotice)) {
    errors.push(`apps/felan/NOTICE is missing ${requiredNotice}`);
  }
}

const daemonNotice = readFileSync(resolve(root, 'apps/daemon/NOTICE'), 'utf8');
for (const requiredNotice of ['@felan-ai/daemon', 'Koffi 3.3.2', '@napi-rs/keyring 1.3.0', '@earendil-works/pi-tui']) {
  if (!daemonNotice.includes(requiredNotice)) errors.push(`apps/daemon/NOTICE is missing ${requiredNotice}`);
}

if (errors.length > 0) {
  for (const error of errors) console.error(error);
  process.exit(1);
}
console.log(`Validated ${packages.length} permissively licensed production package versions`);
