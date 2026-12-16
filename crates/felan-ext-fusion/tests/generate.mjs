import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { collect } from './cases.mjs';

const pkg = new URL('../../../original/packages/ext-fusion/dist/index.js', import.meta.url);
const root = await mkdtemp('/tmp/felan-fusion-oracle-');
async function record(path, value) {
  const file = new URL(path, import.meta.url);
  const text = JSON.stringify(value, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(file, text);
  else if (await readFile(file, 'utf8') !== text) throw Error(`Original differs: ${file.pathname}`);
}
try {
  for (const [k, d] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[k] = `${root}/${d}`;
    await mkdir(process.env[k]);
  }
  if (await access(pkg).then(() => true, () => false)) {
    const fusion = await import(pkg);
    await record('../src/config.json', fusion.FUSION_CONFIG);
    await collect(fusion, record);
  } else console.error('SKIP: ext-fusion/dist is missing');
} catch (error) {
  if (error.code !== 'ERR_MODULE_NOT_FOUND' || !error.message.includes('/dist/')) throw error;
  console.error(`SKIP: built TypeScript dependency is missing. ${error.message}`);
} finally { await rm(root, { recursive: true, force: true }); }
