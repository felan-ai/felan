import assert from 'node:assert/strict';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { captureScenario } from '../../tools/session-compare/capture.mjs';
import { differences } from '../../tools/session-compare/normalize.mjs';

const args = process.argv.slice(2);
const rust = args.find(arg => arg.startsWith('--daemon-cmd='))?.slice(13);
const reference = args.find(arg => arg.startsWith('--reference='))?.slice(12);
const write = args.includes('--write');
assert(args.length === Number(Boolean(reference)) + Number(write) + Number(Boolean(rust)));
assert(!write || (!rust && reference), 'Record the original into a fresh --reference directory');
assert.equal(process.version, 'v22.23.4');
const work = await mkdtemp('/tmp/cc-k7b-');
try {
  const scenario = JSON.parse(await readFile(new URL('./claude-code.json', import.meta.url), 'utf8'));
  const host = JSON.parse(await readFile(new URL('../host.m1.json', import.meta.url), 'utf8'));
  host.extensions.push({ package: '@felan-ai/ext-claude-code' });
  const hostConfig = join(work, 'host.json');
  await writeFile(hostConfig, JSON.stringify(host), { mode: 0o600 });
  const quote = value => "'" + value.replaceAll("'", "'\\''") + "'";
  const node = quote(process.execPath);
  const cli = quote(fileURLToPath(new URL('../fixtures/claude-cli.mjs', import.meta.url)));
  scenario.tools = { node: { script: `exec ${node} "$@"` }, claude: { script: `exec ${node} ${cli} "$@"` } };
  scenario.model = { hostConfig: pathToFileURL(hostConfig) };
  const actual = await captureScenario(scenario, rust, 'k7b');
  if (write) {
    assert.deepEqual(differences(await captureScenario(scenario, undefined, 'k7b'), actual), []);
    await mkdir(reference, { recursive: false, mode: 0o700 });
    await writeFile(join(reference, 'capture.json'), JSON.stringify(actual), { flag: 'wx', mode: 0o600 });
    console.log('k7b/claude-code recorded twice');
  } else {
    const oracle = reference ? join(reference, 'capture.json') : new URL('../../../crates/felan-ext-claude-code/tests/cli-k7b-capture.json', import.meta.url);
    const expected = JSON.parse(await readFile(oracle, 'utf8'));
    const diff = differences(expected, actual);
    if (diff.length) throw Error(`k7b/claude-code: ${diff.join('\n')}`);
    console.log('k7b/claude-code matched');
  }
} finally {
  await rm(work, { recursive: true, force: true });
}
