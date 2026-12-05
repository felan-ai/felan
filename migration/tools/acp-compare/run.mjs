import assert from 'node:assert/strict';
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { capture } from './driver.mjs';
import { trustedExecutable } from './isolation.mjs';
import { differences, normalized, rules } from './normalize.mjs';
import { scenarios } from '../../acp-cases/scenarios/catalog.mjs';

const reference = fileURLToPath(new URL('../../acp-cases/reference/', import.meta.url));
const usage = `Usage:
  node migration/tools/acp-compare/run.mjs record [--case <name>]
  node migration/tools/acp-compare/run.mjs compare (--client ts | --client-cmd <executable>) [--daemon ts | --daemon-cmd <executable>] [--case <name>]`;

async function main() {
  const { values, positionals } = parseArgs({ options: {
    client: { type: 'string' }, 'client-cmd': { type: 'string' }, daemon: { type: 'string' },
    'daemon-cmd': { type: 'string' }, case: { type: 'string', multiple: true }, help: { type: 'boolean' },
  }, allowPositionals: true });
  if (values.help) { console.log(usage); return; }
  const [mode] = positionals;
  assert(positionals.length === 1 && ['record', 'compare'].includes(mode), usage);
  const { client: knownClient, 'client-cmd': clientCmd, daemon: knownDaemon, 'daemon-cmd': daemonCmd } = values;
  if (mode === 'record') assert(!knownClient && !clientCmd && !knownDaemon && !daemonCmd, 'Record only supports TypeScript');
  else assert((knownClient === 'ts' && !clientCmd) || (!knownClient && clientCmd), 'Choose one client');
  assert(!knownDaemon || knownDaemon === 'ts' && !daemonCmd, 'Choose one daemon');
  const client = clientCmd ? trustedExecutable(clientCmd) : 'ts';
  const daemon = daemonCmd ? trustedExecutable(daemonCmd) : 'ts';
  const names = values.case ?? Object.keys(scenarios);
  assert(new Set(names).size === names.length && names.every(name => Object.hasOwn(scenarios, name)), 'Choose existing cases once each');
  const controller = new AbortController();
  for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => controller.abort(new Error(signal)));
  console.log('Normalization rules:');
  for (const [name, explanation] of Object.entries(rules)) console.log(`  ${name}: ${explanation}`);
  let passed = 0;
  for (const name of names) {
    controller.signal.throwIfAborted();
    const dir = join(reference, name);
    try {
      const first = await capture(scenarios[name], client, daemon, controller.signal);
      const result = normalized(first.artifacts, first.meta);
      const second = mode === 'record' && !first.error ? await capture(scenarios[name], 'ts', 'ts', controller.signal) : undefined;
      if (mode === 'record' && first.error) throw first.error;
      const expected = second ? result : Object.fromEntries(readdirSync(dir).sort().map(file => [file, readFileSync(join(dir, file), 'utf8')]));
      const actual = second ? normalized(second.artifacts, second.meta) : result;
      const diff = differences(expected, actual);
      const error = first.error ?? second?.error;
      if (diff.length || error) {
        console.error(`${name}:\n${diff.map(item => `  ${item}\n`).join('')}${error ? `  ${error.message}` : ''}`.trimEnd());
        continue;
      }
      if (mode === 'record') {
        mkdirSync(dir, { recursive: true });
        for (const [file, value] of Object.entries(result)) writeFileSync(join(dir, file), value);
      }
      passed++;
      console.log(`${name}: ${mode === 'record' ? 'recorded twice' : 'matched'}`);
    } catch (error) {
      console.error(`${name}: ${error.message}`);
    }
  }
  console.log(`${passed}/${names.length} cases ${mode === 'record' ? 'recorded' : 'matched'}`);
  if (passed !== names.length) process.exitCode = 1;
}

main().catch(error => { console.error(error.message); process.exitCode = 1; });
