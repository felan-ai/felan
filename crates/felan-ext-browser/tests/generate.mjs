import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import crypto from 'node:crypto';
import { syncBuiltinESMExports } from 'node:module';
import { helpers } from './helpers.mjs';
import { policies } from './policies.mjs';
import { offlineEnvironment } from '../../../migration/tools/offline-environment.mjs';
import { cases, collect } from './cases.mjs';
const root = new URL('../../../original/packages/ext-browser/dist/', import.meta.url);
const temp = await mkdtemp('/tmp/felan-browser-oracle-');
const record = async (path, data) => {
  const file = new URL(path, import.meta.url), text = data + '\n';
  if (process.argv.includes('--write') || path === 'cases.jsonl' && process.argv.includes('--write-cases')) {
    await writeFile(file, text);
  } else if (await readFile(file, 'utf8') !== text) throw Error(`Stale fixture: ${path}`);
};
try {
  for (const key of ['HOME', 'TMPDIR', 'PI_CODING_AGENT_DIR', 'FELAN_AGENT_DIR']) {
    process.env[key] = `${temp}/${key}`;
    await mkdir(process.env[key]);
  }
  Object.assign(process.env, offlineEnvironment(temp));
  let sequence = 0;
  crypto.randomUUID = () =>
    `aabbccdd-${(++sequence).toString(16).padStart(4, '0')}-4000-8000-000000000000`;
  syncBuiltinESMExports();
  const { default: extension, BROWSER_CONFIG } = await import(new URL('extension.js', root));
  const services = await import(new URL('service.js', root));
  await record('helpers.json', JSON.stringify(await helpers(root), null, 2));
  await record(
    'policies.jsonl',
    policies(await import(new URL('command-policy.js', root))).map((v) => JSON.stringify(v)).join('\n'),
  );
  const rows = [];
  let defs;
  for (const input of cases) {
    const { scenario, registrations } = await collect(extension, services, input);
    rows.push(scenario);
    if (input.auth && !defs) defs = registrations;
  }
  await record(
    '../src/definition.json',
    JSON.stringify(
      {
        ...defs,
        config: BROWSER_CONFIG,
        optional: extension.serviceRequirements.optional.map((c) => c.key),
      },
      null,
      2,
    ),
  );
  await record('cases.jsonl', rows.map((v) => JSON.stringify(v)).join('\n'));
} catch (e) {
  if (e.code !== 'ERR_MODULE_NOT_FOUND' || !e.message.includes('/dist/')) throw e;
  console.error(`Skipping browser live oracle: built TypeScript dependency is missing. ${e.message}`);
} finally {
  await rm(temp, { recursive: true, force: true });
}
