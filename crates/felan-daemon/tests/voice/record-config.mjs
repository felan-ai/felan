import { mkdtemp, mkdir, writeFile, readFile, rm } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';
const root = await mkdtemp('/tmp/felan-k58-config-');
try {
  const agentDir = join(root, 'agent');
  await mkdir(agentDir);
  await writeFile(join(agentDir, 'settings.json'), '{}', { mode: 0o600 });
  const { DaemonConfiguration } = await import('../../../../original/apps/felan/dist/providers/configuration.js');
  const config = new DaemonConfiguration({ agentDir, definitions: [], assertCurrent() {} });
  const operations = [
    ['set', 'global', { voice: { model: 'openai-codex/gpt-live-1.1-codex', voice: 'cove', key: 'f8', updates: 'immediate', language: 'en' } }],
    ['set', 'global', { skillCommands: false }],
    ['get', 'global'], ['get', 'project'], ['get', 'session'],
    ['set', 'global', { voice: { voice: 'marin', updates: 'after-you-speak', language: 'fr' } }],
    ['get', 'global'],
    ['prepare', 'session', { voice: { key: 'f8' } }],
    ['set', 'project', { voice: {} }],
    ['set', 'global', { voice: {} }], ['get', 'global'],
  ];
  const cases = [];
  for (const [method, scope, values] of operations) {
    let result;
    try {
      if (method === 'get') {
        const answer = await config.get(scope);
        result = { writable: answer.writable, ...(answer.values.voice === undefined ? {} : { voice: answer.values.voice }) };
      } else {
        await config[method](scope, values);
        result = {};
      }
    } catch (error) { result = { error: error.message }; }
    cases.push({ method, scope, ...(values === undefined ? {} : { values }), result, settings: JSON.parse(await readFile(join(agentDir, 'settings.json'), 'utf8')) });
  }
  await writeFile(fileURLToPath(new URL('config.json', import.meta.url)), JSON.stringify(cases, null, 2) + '\n');
  console.log(`Recorded ${cases.length} configuration cases.`);
} finally { await rm(root, { recursive: true, force: true }); }
