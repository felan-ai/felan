import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { collect } from './cases.mjs';

const pkg = new URL('../../../original/packages/ext-ask-user/', import.meta.url);
const temp = await mkdtemp('/tmp/felan-ask-user-oracle-');
async function record(path, value) {
  const file = new URL(path, import.meta.url);
  const bytes =
    (Array.isArray(value) ? value.map((v) => JSON.stringify(v)).join('\n') : JSON.stringify(value, null, 2)) +
    '\n';
  if (process.argv.includes('--write')) await writeFile(file, bytes);
  else if (await readFile(file, 'utf8') !== bytes) throw Error(`Stale fixture: ${fileURLToPath(file)}`);
}
try {
  for (
    const [k, d] of Object.entries({
      HOME: 'home',
      FELAN_AGENT_DIR: 'agent',
      PI_CODING_AGENT_DIR: 'pi',
      TMPDIR: 'tmp',
    })
  ) {
    process.env[k] = `${temp}/${d}`;
    await mkdir(process.env[k]);
  }
  const entry = new URL('dist/extension.js', pkg);
  if (!await access(entry).then(() => true, () => false)) {
    console.error('Skipping live ask-user oracle: built TypeScript package is missing.');
  } else {
    const { default: extension } = await import(entry);
    let capability, tool;
    extension({ ui: {}, registerCapability: (c) => capability = c, registerTool: (t) => tool = t });
    const { name, description, parameters, label, executionMode, promptSnippet, promptGuidelines } = tool;
    await record('../src/definition.json', {
      capability,
      declaration: { name, description, parameters },
      label,
      executionMode,
      promptSnippet,
      promptGuidelines,
    });
    const { fixture, large } = await collect(pkg, extension, tool);
    for (const [name, rows] of Object.entries(fixture)) await record(`./fixtures/${name}.jsonl`, rows);
    if (process.argv.includes('--large')) console.log(JSON.stringify(await large()));
  }
} catch (error) {
  if (error.code !== 'ERR_MODULE_NOT_FOUND' || !error.message.includes('/dist/')) throw error;
  console.error(`Skipping live ask-user oracle: built TypeScript dependency is missing. ${error.message}`);
} finally {
  await rm(temp, { recursive: true, force: true });
}
