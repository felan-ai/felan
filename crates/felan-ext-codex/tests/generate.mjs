import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { collect } from './cases.mjs';

const pkg = new URL('../../../original/packages/ext-codex/dist/index.js', import.meta.url);
const root = await mkdtemp('/tmp/felan-codex-oracle-');
async function record(path, value) {
  const file = new URL(path, import.meta.url);
  const text = JSON.stringify(value, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(file, text);
  else if (await readFile(file, 'utf8') !== text) throw Error(`Original differs: ${file.pathname}`);
  console.log(`${process.argv.includes('--write') ? 'Recorded' : 'Matched'} ${path}`);
  if (path === 'request.json') {
    console.log(`${value.priorityIds.length} identifiers, ${value.priority.length * value.priorityIds.length} priority cases, ${value.traces.reduce((n, trace) => n + trace.steps.length, 0)} request steps`);
  } else if (path === 'policy.json') console.log(`${value.matrix.length} policy cases`);
}
try {
  for (const [k, d] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[k] = `${root}/${d}`;
    await mkdir(process.env[k]);
  }
  if (await access(pkg).then(() => true, () => false)) {
    const codex = await import(pkg);
    await record('../src/config.json', codex.CODEX_CONFIG);
    const [tool] = codex.createCodexTools({cwd:root});
    const {name,label,description,promptSnippet,promptGuidelines,parameters,executionMode}=tool;
    await record('../src/patch-definition.json',{name,label,description,promptSnippet,promptGuidelines,parameters,executionMode});
    await collect(codex, record);
    await (await import("./images.mjs")).collectImages(codex, record);
    await (await import("./patch.mjs")).collectPatches(codex, record, root);
  } else console.error('SKIP: ext-codex/dist is missing');
} catch (error) {
  if (error.code !== 'ERR_MODULE_NOT_FOUND' || !error.message.includes('/dist/')) throw error;
  console.error(`SKIP: built TypeScript dependency is missing. ${error.message}`);
} finally { await rm(root, { recursive: true, force: true }); }
