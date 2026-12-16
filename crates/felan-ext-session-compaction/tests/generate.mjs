import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { collect } from './cases.mjs';

const pkg = new URL('../../../original/packages/ext-session-compaction/dist/index.js', import.meta.url);
const core = new URL('../../../original/packages/agent-core/dist/index.js', import.meta.url);
const temp = await mkdtemp('/tmp/felan-session-compaction-oracle-');
async function record(path, value) {
  const file = new URL(path, import.meta.url);
  const data = JSON.stringify(value, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(file, data);
  else if (await readFile(file, 'utf8') !== data) throw Error(`Stale fixture: ${path}`);
}
try {
  for (const [k,d] of Object.entries({HOME:'home', FELAN_AGENT_DIR:'agent', PI_CODING_AGENT_DIR:'pi', TMPDIR:'tmp'})) {
    process.env[k] = `${temp}/${d}`;
    await mkdir(process.env[k]);
  }
  if (!(await Promise.all([pkg,core].map(p=>access(p).then(()=>true,()=>false)))).every(Boolean)) {
    console.warn('SKIP: ext-session-compaction or agent-core dist is missing.');
  } else {
    const {default:extension} = await import(pkg);
    const {getExtensionConfigDefinition} = await import(core);
    const registrations = [];
    let tool;
    for (const enabled of [true,false]) {
      const hooks=[];
      await extension({ runtime:{}, config:{compactBeforeCacheExpiry:enabled}, on:(name)=>hooks.push(name),registerTool:t=>{tool=t;} });
      registrations.push({enabled,hooks});
    }
    const {name,label,description,promptSnippet,parameters} = tool;
    await record('../src/definition.json',{name,label,description,promptSnippet,parameters});
    await record('../src/config.json',getExtensionConfigDefinition(extension));
    await record('registrations.json',registrations);
    const { collectSummary } = await import('./summary-cases.mjs');
    await record('summary.json',await collectSummary(pkg));
    await record('recall.json',await collect(tool));
  }
} catch (error) {
  if (error.code !== 'ERR_MODULE_NOT_FOUND' || !error.message.includes('/dist/')) throw error;
  console.warn(`SKIP: built TypeScript dependency is missing. ${error.message}`);
} finally { await rm(temp,{recursive:true,force:true}); }
