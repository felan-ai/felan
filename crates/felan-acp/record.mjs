import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { capture } from '../../migration/tools/acp-compare/driver.mjs';
import { normalized } from '../../migration/tools/acp-compare/normalize.mjs';
import { scenarios } from '../../migration/acp-cases/scenarios/catalog.mjs';

const names = [
  'initialize-default', 'initialize-newer-version', 'initialize-terminal-auth',
  'initialize-legacy-terminal-auth', 'initialize-file-terminal-form', 'unknown-method',
  'invalid-initialize', 'authenticate-unsupported', 'new-bad-cwd',
  'new-missing-mcp-servers', 'new-additional-directories', 'close-unknown-session',
  'prompt-unknown-session', 'cancel-unknown-session',
];
const controller = new AbortController();
for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => controller.abort(new Error(signal)));
async function record(name) {
  const { artifacts, meta, error } = await capture(scenarios[name], 'ts', 'ts', controller.signal);
  if (error) throw error;
  assert.equal(artifacts['daemon-frames.jsonl'], '', `${name} must not start a daemon`);
  const exchange = normalized(artifacts, meta)['exchange.jsonl'];
  return exchange;
}

const cases = {};
for (const name of names) {
  const exchange = await record(name);
  assert.equal(await record(name), exchange, name);
  cases[name] = exchange.trimEnd().split('\n').map(line => JSON.parse(line));
}
writeFileSync(new URL('./wire-cases.json', import.meta.url), JSON.stringify(cases, null, 2) + '\n');
console.log(`Recorded ${names.length} cases twice.`);
